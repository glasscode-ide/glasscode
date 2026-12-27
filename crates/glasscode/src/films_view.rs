//! The Films page (docs/show-me-how-design.md, 6.2): every film on this computer as a card, newest
//! first, with the ones being made before them; and the films that are ready (6.7): the strip over
//! the session a film came from and over the one that made it, the film on the Pull request tab,
//! and "Film ready". The chapters of a walkthrough stand on one card and under one strip, and are
//! told of once.
//!
//! What is shown and what can be done is settled in the core (`glasscode_core::video::shelf`). The
//! list and the pictures are read in the background ([`Workspace::films_look`]): when the app
//! starts, as the strips need the list too, when the page opens, and when a film was made, played
//! or deleted. Nothing is read while drawing. Pictures are read only while the page shows.
//!
//! A film is played, shown in its folder and deleted through the `video.*` ops, as the `glasscode`
//! command does it, so the gate and the journal see it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glasscode_core::model::{Session, pr_ref};
use glasscode_core::ops::job::Job;
use glasscode_core::video::answers;
use glasscode_core::video::films::{Film, Part};
use glasscode_core::video::shelf::{self, Deed, Look, Shelved};
use glasscode_core::video::tab::{Stage, Stamp};
use glasscode_core::video::voice::Narrator;
use glasscode_core::{day, paths};
use gpui::{AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, KeyDownEvent, ObjectFit, RenderImage, SharedString, Stateful, Window, div, prelude::*};
use serde_json::json;

use crate::backdrop;
use crate::center::Center;
use crate::icons;
use crate::shell::View;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::tickets_view::search_field;
use crate::ui;
use crate::video_ops::Making;
use crate::video_tab::{quiet, to_image};
use crate::workspace::Workspace;

/// The width of the page's column at 100 %, as on the Pull requests page.
const MAX_WIDTH: f32 = 960.;
const MARGIN: f32 = 20.;
const GAP: f32 = 16.;
/// The least width of a card; as many stand in a row as fit.
const CARD: f32 = 220.;
/// The height of what stands in the header.
const BAR: f32 = 32.;
/// Below this room the search field and the projects have a line of their own.
const NARROW: f32 = 620.;
/// The most of a picture that is kept, in pixels a side: a card is never wider than this at 130 %.
const PIXELS: u32 = 640;

// ----- the model ---------------------------------------------------------------------------------

/// The list that is open over the page.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Menu {
    Projects,
    /// What can be done with this film.
    Film(String),
    /// The same, on the card of its pull request.
    Pull(String),
    /// Who narrates a film when nobody says otherwise, in Settings.
    Narrator,
}

/// Everything a click does here: one place says it ([`Workspace::films_act`]).
#[derive(Clone)]
enum Act {
    Make,
    Menu(Menu),
    /// Show the films of this project; None for all of them.
    Project(Option<String>),
    /// Forget the search and the project.
    ShowAll,
    Cancel(Arc<Job>),
    /// Show the film that this session makes: its tab, with the storyboard that waits for the person.
    Look(String),
    /// Play this film, or show it in its tab: a walkthrough, whose chapters are picked there.
    Open(String),
    /// This narrator, from now on.
    Narrator(Narrator),
    /// A new film of this pull request, asked for from this session.
    Pull { repo: String, number: u64, session: String },
    Do(String, Deed),
    /// The ✕ of a strip, for the films it speaks of.
    PutAway(Vec<String>),
}

pub struct FilmsPage {
    /// Every film on this computer, newest first, as last read; also those of hidden projects
    /// ([`Workspace::films_shown`]).
    list: Vec<Shelved>,
    /// It was read once.
    known: bool,
    /// Why it could not be read the last time.
    error: Option<String>,
    pictures: HashMap<String, (Stamp, Arc<RenderImage>)>,
    /// The films whose picture was asked for by something that shows it small ([`Workspace::film_thumb`]),
    /// until the list is read again.
    asked: std::cell::RefCell<HashSet<String>>,
    /// Counts the looks at the disk.
    look: u64,
    query: Entity<TextInput>,
    project: Option<String>,
    /// The page's controls, or those of the Show me how tab, were given the keyboard.
    pub(crate) keys: bool,
    menu: Option<Menu>,
    /// The menu opens over its button: that is low in the window.
    up: bool,
    /// What opened it with the keyboard, which goes back there.
    from: Option<FocusHandle>,
    /// What had the keyboard before a list outside the page took it.
    back: Option<FocusHandle>,
    /// The menu that a press outside it closed, and when: the press may be on its own button.
    closed: Option<(Menu, Instant)>,
    /// The keyboard is on the page, and on no control of it.
    focus: FocusHandle,
    /// The page was not shown yet since the person came to it: it takes the keyboard then.
    arrives: bool,
    /// The film sessions whose turn "Film ready" told of: their "finished" would say it again.
    pub(crate) told: HashSet<String>,
}

impl FilmsPage {
    pub fn new(cx: &mut Context<Workspace>) -> FilmsPage {
        let query = cx.new(|cx| TextInput::new("Search", cx).reached());
        cx.subscribe(&query, |_: &mut Workspace, query, event: &InputEvent, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Cancel => query.update(cx, |query, cx| query.set_text("", cx)),
            InputEvent::Submit => {}
        })
        .detach();
        FilmsPage { list: Vec::new(), known: false, error: None, pictures: HashMap::new(), asked: Default::default(), look: 0, query, project: None, keys: false, menu: None, up: false, from: None, closed: None, back: None, focus: cx.focus_handle(), arrives: false, told: HashSet::new() }
    }

    fn get(&self, id: &str) -> Option<&Shelved> {
        self.list.iter().find(|shelved| shelved.film.id == id)
    }
}

/// How many cards stand in a row of `room`.
fn columns(room: f32) -> u16 {
    ((room + GAP) / (CARD + GAP)).floor().clamp(1., 4.) as u16
}

/// The picture of the film `id`, read and drawn at most `most` pixels wide: call it in the background.
pub(crate) fn read_picture(id: &str, most: u32) -> Option<(Stamp, Arc<RenderImage>)> {
    let picture = shelf::picture(&paths::root(), id, None)?;
    Some((picture.stamp, to_image(&picture.bytes?, most)?))
}

/// `element` does `act`.
fn does(element: Stateful<Div>, act: Act, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
        cx.stop_propagation();
        this.films_act(act.clone(), event, window, cx)
    }))
}

impl Workspace {
    /// The person goes to the view `to`: a list left open stays behind, and the Films page takes the
    /// keyboard when it is shown.
    pub(crate) fn films_view_changes(&mut self, to: View) {
        if self.view != to {
            self.films.menu = None;
            self.films.arrives = to == View::Films;
        }
    }

    /// Show the page, and read the list again.
    pub fn show_films(&mut self, cx: &mut Context<Self>) {
        self.enter(View::Films);
        self.menu_open = false;
        self.films.menu = None;
        self.films_look(cx);
        cx.notify();
    }

    // ----- what the disk says -------------------------------------------------------------------------

    /// Read the list in the background, and, while the page shows, the pictures it has not yet.
    pub(crate) fn films_look(&mut self, cx: &mut Context<Self>) {
        self.films.look += 1;
        let look = self.films.look;
        cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async { shelf::read(&paths::root()) }).await;
            let wanted = this.update(cx, |ws, cx| ws.films_are(look, read, cx)).unwrap_or_default();
            for (id, had) in wanted {
                let film = id.clone();
                let drawn = cx
                    .background_spawn(async move {
                        let picture = shelf::picture(&paths::root(), &film, had.as_ref())?;
                        let image = to_image(&picture.bytes?, PIXELS)?;
                        Some((picture.stamp, image))
                    })
                    .await;
                let goes_on = this.update(cx, |ws, cx| {
                    if ws.films.look != look {
                        return false;
                    }
                    if let Some(drawn) = drawn {
                        if let Some((_, old)) = ws.films.pictures.insert(id, drawn) {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                    }
                    ws.view == View::Films
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Take the list as it was `read`. The films whose picture is to be read next, with the one that
    /// is shown of each.
    fn films_are(&mut self, look: u64, read: anyhow::Result<Vec<Shelved>>, cx: &mut Context<Self>) -> Vec<(String, Option<Stamp>)> {
        if self.films.look != look {
            return Vec::new();
        }
        match read {
            Ok(list) => {
                // Only a list that was read whole says which films are gone.
                if shelf::forget_gone(&mut self.state.film_strips_dismissed, &list) {
                    self.save();
                }
                let gone: Vec<String> = self.films.pictures.keys().filter(|id| list.iter().all(|shelved| shelved.film.id != **id)).cloned().collect();
                for (_, image) in gone.iter().filter_map(|id| self.films.pictures.remove(id)) {
                    cx.drop_image(image, None);
                }
                (self.films.list, self.films.error) = (list, None);
            }
            Err(error) => {
                log::warn!("films: the list could not be read: {error:#}");
                self.films.error = Some(format!("{error:#}"));
            }
        }
        self.films.known = true;
        self.films.asked.borrow_mut().clear();
        cx.notify();
        if self.view != View::Films {
            return Vec::new();
        }
        self.films_shown().map(|shelved| (shelved.film.id.clone(), self.films.pictures.get(&shelved.film.id).map(|(stamp, _)| stamp.clone()))).collect()
    }

    /// The picture of the film `id` as something small shows it: a strip, a tile, the card of a pull
    /// request. One that was not read yet is read now, in the background, and only once.
    pub(crate) fn film_thumb(&self, id: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some((_, picture)) = self.films.pictures.get(id) {
            return Some(picture.clone());
        }
        if !self.films.asked.borrow_mut().insert(id.to_string()) {
            return None;
        }
        let film = id.to_string();
        cx.spawn(async move |this, cx| {
            let id = film.clone();
            let Some(drawn) = cx.background_spawn(async move { read_picture(&film, PIXELS) }).await else { return };
            let _ = this.update(cx, |ws, cx| {
                if let Some((_, old)) = ws.films.pictures.insert(id, drawn) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// [`Workspace::film_thumb`] in its box, with the sign of a film until it is there.
    pub(crate) fn film_thumb_box(&self, id: &str, radius: f32, cx: &mut Context<Self>) -> Div {
        match self.film_thumb(id, cx) {
            Some(picture) => ui::picture_box(Some(picture), ObjectFit::Cover, radius),
            None => ui::picture_blank(radius),
        }
    }

    /// The films the person sees, a walkthrough as one card.
    pub(crate) fn films_cards(&self) -> Vec<Vec<&Shelved>> {
        shelf::cards(&self.films.list).into_iter().filter(|card| self.film_shows(card[0])).collect()
    }

    /// On the Films page and in the Show me how tab, where the keyboard goes from control to control, one
    /// that had it can go from the screen: the window takes it, so that the shortcuts go on working.
    pub(crate) fn films_keep_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let over = self.active_session().map(|session| session.id.clone());
        let here = self.view == View::Films || (self.view == View::Sessions && self.film_tabs.front(over.as_deref(), self.today.navigated_at).is_some());
        // Also when the page itself went, after it was given the keyboard.
        if (std::mem::take(&mut self.films.keys) || here) && self.modal.is_none() && self.palette.is_none() {
            let to = window.focus_lost_restore_target(cx).unwrap_or_else(|| self.focus_handle_ref().clone());
            window.focus(&to, cx);
        }
    }

    /// Whether the page has the film `id`, so that it can be deleted.
    pub(crate) fn film_is_listed(&self, id: &str) -> bool {
        self.films.get(id).is_some()
    }

    /// The films the person sees: none of a project that is switched off, as `video.list` has it.
    fn films_shown(&self) -> impl Iterator<Item = &Shelved> {
        self.films.list.iter().filter(|shelved| self.film_shows(shelved))
    }

    fn film_shows(&self, shelved: &Shelved) -> bool {
        shelved.film.project.as_deref().is_none_or(|project| !self.state.is_hidden(project))
    }

    // ----- what a click does --------------------------------------------------------------------------

    fn films_act(&mut self, act: Act, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let closed = self.films.closed.take();
        let menu = self.films.menu.clone();
        self.films_menu_shut(window, cx);
        match act {
            Act::Make => self.open_film_form(window, cx),
            Act::Menu(which) => {
                let just_closed = closed.is_some_and(|(closed, at)| closed == which && at.elapsed() < Duration::from_millis(400));
                if menu.as_ref() != Some(&which) && !just_closed {
                    self.films.up = event.position().y > window.viewport_size().height * 0.6;
                    let had = window.focused(cx);
                    match event {
                        ClickEvent::Keyboard(_) => self.films.from = had,
                        // In Settings and beside a session the list takes the keyboard, so that Esc closes it.
                        _ if matches!(which, Menu::Narrator | Menu::Pull(_)) => {
                            self.films.back = had;
                            window.focus(&self.films.focus.clone(), cx);
                        }
                        _ => {}
                    }
                    self.films.menu = Some(which);
                }
            }
            Act::Open(id) => self.film_show(&id, window, cx),
            Act::Narrator(narrator) => {
                self.state.film_defaults.narrator = narrator;
                self.save();
            }
            Act::Pull { repo, number, session } => self.film_pull_request(&repo, number, Some(session), window, cx),
            Act::Project(project) => self.films.project = project,
            Act::ShowAll => {
                self.films.project = None;
                self.films.query.update(cx, |query, cx| query.set_text("", cx));
            }
            Act::Cancel(job) => job.cancel(),
            Act::Look(session) => self.film_tab_of(&session, window, cx),
            Act::Do(film, deed) => self.film_do(&film, deed, window, cx),
            Act::PutAway(films) => {
                self.state.film_strips_dismissed.extend(films);
                self.save();
            }
        }
    }

    /// Close the open menu. The keyboard goes back to what opened it. Whether one was open.
    fn films_menu_shut(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.films_keys_back(window, cx);
        self.films.menu.take().is_some()
    }

    fn films_keys_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (from, back) = (self.films.from.take(), self.films.back.take());
        if let Some(to) = from.or(back) {
            window.focus(&to, cx);
        }
    }

    /// Tab goes from control to control, Esc closes the menu that is open and the arrows go through it.
    fn films_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ui::tab_moves(event, window, cx) {
            return;
        }
        // Only a menu that the keyboard opened has it.
        let in_menu = self.films.menu.is_some() && self.films.from.is_some();
        match event.keystroke.key.as_str() {
            "escape" if self.films_menu_shut(window, cx) => {}
            "down" if in_menu => window.focus_next(cx),
            "up" if in_menu => window.focus_prev(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Do `deed` with the film `id`.
    pub(crate) fn film_do(&mut self, id: &str, deed: Deed, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shelved) = self.films.get(id).cloned() else { return };
        match deed {
            Deed::Play => self.film_play(id, window, cx),
            Deed::ShowInFolder => {
                self.run_op_named("video.open", json!({ "film": id, "folder": true }), window, cx);
                self.films_look(cx);
            }
            Deed::CopyPath | Deed::CopySmallPath => {
                if let Some(path) = if deed == Deed::CopyPath { shelved.path } else { shelved.small } {
                    self.film_copy_path(&path, cx);
                }
            }
            Deed::SaveCopy => {
                if let Some(path) = shelved.path {
                    self.film_save_copy(&shelved.film.title, path, cx);
                }
            }
            Deed::OpenSession => {
                if let Some(session) = self.film_opens(&shelved.film).map(str::to_string) {
                    self.open_session(&session, window, cx);
                }
            }
            Deed::Delete => {
                let storyboard = shelf::only_film_of(&self.films.list, id).is_some_and(|maker| self.state.session(maker).is_some());
                let title = match &shelved.film.chapter {
                    Some(chapter) => format!("{} ({})", shelved.film.title, chapter.part().words()),
                    None => shelved.film.title,
                };
                self.modal = Some(crate::dialogs::Modal::ConfirmDeleteFilm { id: id.into(), title, there: shelved.path.is_some(), storyboard });
            }
        }
    }

    /// Play the film `id` in the system's player. One that cannot be played says why in the window,
    /// which comes to the front for that: "Film ready" can be answered from behind another program.
    pub(crate) fn film_play(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.films.get(id).is_none_or(|shelved| shelved.path.is_none()) {
            cx.activate(true);
            window.activate_window();
        }
        self.run_op_named("video.open", json!({ "film": id, "folder": false }), window, cx);
        // Its file may be gone since the last look: its card says so then.
        self.films_look(cx);
    }

    /// The person said yes to "Delete this film?".
    pub(crate) fn film_delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.run_op_named("video.delete", json!({ "film": id }), window, cx);
    }

    /// The session that "Open its session" opens.
    fn film_opens<'a>(&self, film: &'a Film) -> Option<&'a str> {
        shelf::session_of(film, |id| self.state.session(id).is_some_and(|session| !self.state.session_hidden(session)))
    }

    // ----- a film that is ready -----------------------------------------------------------------------

    /// A film came out: a notification says so, with Open to play it. When it gives none (the
    /// person looks at the film's place, or has quiet hours), the window says it for a moment. `name`
    /// is what it is called (`shelf::news`): the chapters of a walkthrough are told of once.
    pub(crate) fn film_is_ready(&mut self, film: &Film, name: String, cx: &mut Context<Self>) {
        if film.project.as_deref().is_some_and(|project| self.state.is_hidden(project)) {
            return;
        }
        let on_screen = self.film_on_screen(film);
        if !self.notify_film(&film.id, &name, on_screen, cx) {
            self.show_toast(format!("Film ready: {name}"), cx);
        }
        if let Some(maker) = &film.film_session {
            self.film_told(maker);
        }
    }

    /// The person was told what `maker` has for them. It ends its turn next: a popup for that would
    /// say the same thing again.
    pub(crate) fn film_told(&mut self, maker: &str) {
        if self.activity.get(maker) == Some(&glasscode_core::agents::AgentActivity::Working) {
            self.films.told.insert(maker.to_string());
        }
    }

    /// What `maker` was to have for them did not come: its turn's end is news again.
    pub(crate) fn film_not_told(&mut self, maker: &str) {
        self.films.told.remove(maker);
    }

    /// The window shows where the film is: the Films page, a session with its strip, or its tab.
    fn film_on_screen(&mut self, film: &Film) -> bool {
        if self.view == View::Films {
            return true;
        }
        if self.view != View::Sessions || self.center != Center::Session {
            return false;
        }
        let active = self.state.active_session.clone();
        let of_it = active.is_some() && (active == film.session || active == film.film_session);
        let shown = self.today.navigated_at;
        let tab = self.film_tabs.front(active.as_deref(), shown);
        of_it || (film.film_session.is_some() && tab.and_then(|worktree| self.film_tabs.get(&worktree)?.film_session().map(str::to_string)) == film.film_session)
    }

    /// Show the film `id`: play it, or a walkthrough in its tab, where a chapter is picked.
    pub(crate) fn film_show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let walkthrough = self.films.get(id).map(|one| one.film.clone()).filter(|film| film.chapter.is_some());
        if !walkthrough.is_some_and(|film| self.open_film_in_tab(&film, window, cx)) {
            self.film_play(id, window, cx);
        }
    }

    /// The film of a pull request that ▶ shows, when there is one.
    pub(crate) fn film_id_of_pull_request(&self, repo: &str, number: u64) -> Option<String> {
        shelf::of_pull_request(&self.films.list, &pr_ref(repo, number))?.first().map(|one| one.film.id.clone())
    }

    /// The picture of a film with its name and length, then Play, its folder and ✕, over the session
    /// the film came from and over the one that made it. It is the app's, and no part of what was said
    /// there. The chapters of a walkthrough are picked in its tab.
    pub(crate) fn film_strip(&self, session: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = shelf::strip(&self.films.list, session, &self.state.film_strips_dismissed)?;
        let first = &card.first()?.film;
        let play = does(ui::quiet_button("film-strip-play", Some(icons::PLAY), show_word(first)), Act::Open(first.id.clone()), cx);
        let folder = does(ui::quiet_icon("film-strip-folder", icons::FOLDER, Deed::ShowInFolder.label()), Act::Do(first.id.clone(), Deed::ShowInFolder), cx);
        let away = put_away_button("film-strip-away", "Put it away. The film stays on the Films page.");
        let picture = div().flex_none().w(theme::sz(24. * 16. / 9.)).child(self.film_thumb_box(&first.id, 4., cx));
        let strip = strip_line(picture, film_name(&card)).child(play).child(folder).child(does(away, Act::PutAway(card.iter().map(|one| one.film.id.clone()).collect()), cx));
        Some(strip.into_any_element())
    }

    /// The film of a pull request, for the card of its tab: its picture, its name, Play, and the rest
    /// in "…", where another one is asked for from `session`. It has no ✕: it is not in the way there,
    /// and it is where the film is found once its strip was put away.
    pub(crate) fn film_of_pull_request(&self, repo: &str, number: u64, session: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = shelf::of_pull_request(&self.films.list, &pr_ref(repo, number))?;
        let film = &card.first()?.film;
        let when = shelf::when(card.iter().map(|one| one.film.created).max().unwrap_or_default(), day::today());
        let length = [shelf::chapters(&card), Some(answers::length(shelf::seconds(&card))), Some(when)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let menu = Menu::Pull(film.id.clone());
        let open = self.films.menu.as_ref() == Some(&menu);
        let again = Act::Pull { repo: repo.into(), number, session: session.into() };
        let rows = open.then(|| {
            let mut rows = self.film_card_rows(&card, cx);
            rows.insert(0, ui::menu_line().into_any_element());
            rows.insert(0, does(ui::menu_row("gh-film-again", "Make a new film", None, false, true), again, cx).into_any_element());
            self.films_menu(if film.chapter.is_some() { 280. } else { 230. }, rows, cx)
        });
        let more = ui::below(does(ui::opens(ui::quiet_icon("gh-film-more", icons::MORE, "More"), open), Act::Menu(menu), cx), rows, ui::MenuPlace { right: true, up: self.films.up });
        let there = card.iter().any(|one| one.path.is_some());
        let play = there.then(|| does(ui::quiet_button("gh-film-play", None, show_word(film)), Act::Open(film.id.clone()), cx));
        let group = SharedString::from("gh-film");
        let picture = self.film_thumb_box(&film.id, 5., cx).id("gh-film-picture").group(group.clone());
        let picture = match there {
            true => does(ui::reach(picture.cursor_pointer().aria_label(show_word(film)).child(ui::play_mark(group, 22.))), Act::Open(film.id.clone()), cx),
            false => picture,
        };
        let words = div()
            .flex_1()
            .min_w_0()
            .child(div().text_size(theme::sz(13.)).line_height(theme::sz(18.)).font_weight(FontWeight::MEDIUM).text_color(theme::text()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(film.title.clone()))
            .child(one_line(if there { length } else { "Its file is gone.".into() }));
        let line = div().flex().items_center().gap(theme::sz(8.)).child(div().flex_none().w(theme::sz(64.)).child(picture)).child(words).children(play).child(more);
        Some(div().mt_1().pt(theme::sz(10.)).border_t_1().border_color(theme::border()).track_focus(&self.films.focus).on_key_down(cx.listener(Self::films_key_down)).child(line).into_any_element())
    }

    /// Who narrates a film when nobody says otherwise: a row of Settings.
    pub(crate) fn film_narrators(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.state.film_defaults.narrator;
        let open = self.films.menu == Some(Menu::Narrator);
        let button = ui::value_pill("settings-narrator", None, chosen.label(), open).border_color(theme::border()).h(theme::sz(32.));
        let rows = open.then(|| {
            let rows = Narrator::ALL.into_iter().enumerate();
            let rows = rows.map(|(i, one)| does(ui::menu_row(("settings-narrator", i), one.label(), None, one == chosen, true), Act::Narrator(one), cx).into_any_element()).collect();
            self.films_menu(220., rows, cx)
        });
        ui::below(does(ui::opens(button, open), Act::Menu(Menu::Narrator), cx), rows, ui::MenuPlace { right: true, up: self.films.up }).track_focus(&self.films.focus).on_key_down(cx.listener(Self::films_key_down))
    }

    // ----- the page -----------------------------------------------------------------------------------

    pub fn render_films(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The keyboard stands on the page, so that Tab moves in it.
        if self.modal.is_none() && self.palette.is_none() && (std::mem::take(&mut self.films.arrives) || self.focus_handle_ref().is_focused(window)) {
            self.films.keys = true;
            window.focus(&self.films.focus.clone(), cx);
        }
        let room = (self.centre_width() - 2. * MARGIN).min(MAX_WIDTH - 2. * MARGIN);
        let making = self.films_in_progress();
        let any = !making.is_empty() || self.films_shown().next().is_some();
        let words = self.films.query.read(cx).text();
        let projects = shelf::projects(self.films_shown().map(|shelved| &shelved.film));
        // A project whose last film was deleted is no choice any more.
        let project = self.films.project.clone().filter(|project| projects.contains(&project.as_str()));
        let look = Look { words: &words, project: project.as_deref() };
        let body = if !self.films.known {
            glass_panel().py(theme::sz(6.)).child(crate::motion::skeleton_rows("films-loading", 5)).into_any_element()
        } else if let Some(error) = self.films.error.as_ref().filter(|_| !any) {
            glass_panel().px(theme::sz(14.)).py(theme::sz(12.)).text_color(theme::text_soft()).child(format!("The list of films could not be read: {error}.")).into_any_element()
        } else if !any {
            self.films_empty(cx)
        } else {
            let today = day::today();
            let project_of = |film: &Film| film.project.as_deref().and_then(|id| self.state.project(id)).map(|project| project.name.as_str());
            let mut cards: Vec<AnyElement> = making.iter().filter(|making| look.takes_project(making.project.as_deref()) && look.takes_words(&[&making.title])).enumerate().map(|(i, making)| self.films_making(i, making, cx)).collect();
            for card in shelf::cards(&self.films.list).into_iter().filter(|card| self.film_shows(card[0])) {
                let film = &card[0].film;
                let project = project_of(film);
                let session = self.state.session(&film.subject.reference).map(|session| self.session_title(session));
                let subject = shelf::subject(film, session.as_deref());
                if look.takes(&card, project.unwrap_or_default(), &subject) {
                    let when = shelf::when(card.iter().map(|one| one.film.created).max().unwrap_or_default(), today);
                    let said = Said { subject: subject.clone(), rest: project.into_iter().chain([when.as_str()]).map(|part| format!(" · {part}")).collect(), whole: format!("{}\n{subject}\n{}", film.title, shelf::facts(&card, project, today)) };
                    cards.push(self.film_card(&card, said, cx));
                }
            }
            if cards.is_empty() {
                let words = words.trim();
                glass_panel()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme::sz(10.))
                    .py(theme::sz(56.))
                    .child(div().text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::text_soft()).child(if words.is_empty() { "No film here.".to_string() } else { format!("No film has “{words}” in it.") }))
                    .child(does(ui::quiet_button("films-all", None, if project.is_some() || words.is_empty() { "Show all films" } else { "Clear search" }), Act::ShowAll, cx))
                    .into_any_element()
            } else {
                div().grid().grid_cols(columns(room)).gap(theme::sz(GAP)).children(cards).into_any_element()
            }
        };
        let count = shelf::cards(&self.films.list).into_iter().filter(|card| self.film_shows(card[0])).count();
        let header = self.films_header(any, count, room < NARROW, project.as_deref(), window, cx);
        let page = div().flex().flex_col().gap(theme::sz(GAP)).w_full().max_w(theme::sz(MAX_WIDTH)).px(theme::sz(MARGIN)).pt(theme::sz(16.)).pb(theme::sz(24.)).child(header).child(body);
        let scroll = window.use_keyed_state("films-scroll", cx, |_, _| gpui::ScrollHandle::new()).read(cx).clone();
        let layer = self.backdrop_layer(crate::tickets_view::BACKDROP, window, cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .track_focus(&self.films.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.films_key_down(event, window, cx)))
            .child(layer)
            .child(ui::scroll_area("films-scroll", &scroll, div().flex().justify_center().w_full().child(page)))
            .into_any_element()
    }

    /// The page's name with how many films there are, the search and the projects while there is one, and
    /// "New film".
    fn films_header(&self, any: bool, count: usize, narrow: bool, project: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = |project: &str| self.state.project(project).map(|project| project.name.clone());
        let bar = |button: Stateful<Div>| button.h(theme::sz(BAR));
        let find = any.then(|| {
            let query = self.films.query.clone();
            let focused = query.read(cx).focus_handle_clone().is_focused(window);
            let open = self.films.menu == Some(Menu::Projects);
            let value = project.and_then(name).unwrap_or_else(|| "All projects".into());
            let projects = ui::opens(bar(ui::value_pill("films-project", None, value, open).max_w(theme::sz(200.)).border_color(theme::border())), open).aria_label("Films of a project");
            let projects = ui::below(does(projects, Act::Menu(Menu::Projects), cx), open.then(|| self.films_projects(cx)), ui::MenuPlace { right: true, up: false }).flex_none();
            let search = search_field(query, focused).flex_1().min_w(theme::sz(120.)).when(!narrow, |d| d.max_w(theme::sz(260.)));
            div().flex().flex_1().min_w_0().items_center().justify_end().gap(theme::sz(8.)).child(search).child(projects)
        });
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(10.))
            .child(icons::icon(icons::FILM, theme::sz(18.), theme::sz(18.), theme::text_soft()))
            .child(div().text_size(theme::sz(17.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child("Films"))
            .when(count > 0, |d| d.child(div().text_size(theme::sz(13.)).text_color(theme::muted()).child(count.to_string())));
        let make = does(bar(ui::main_button("films-make", Some(icons::PLUS), "New film")), Act::Make, cx);
        let line = div().flex().items_center().gap(theme::sz(8.)).min_h(theme::sz(BAR)).child(title);
        let panel = glass_panel().flex().flex_none().flex_col().gap(theme::sz(10.)).px(theme::sz(14.)).py(theme::sz(10.));
        match find {
            Some(find) if narrow => panel.child(line.child(div().flex_1()).child(make)).child(find),
            Some(find) => panel.child(line.child(find).child(make)),
            // The empty page has its own, in the middle.
            None => panel.child(line),
        }
        .into_any_element()
    }

    /// No film was made yet: what one is.
    fn films_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let card = glass_panel()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::sz(10.))
            .px(theme::sz(24.))
            .py(theme::sz(64.))
            .child(icons::icon(icons::FILM, theme::sz(28.), theme::sz(28.), theme::text_soft()))
            .child(div().text_size(theme::sz(15.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child("No films yet"))
            .child(quiet("A film is a short cartoon with a voice. It explains a session, a pull request, or anything you ask about your code.").max_w(theme::sz(380.)).text_center())
            .child(does(ui::main_button("films-first", Some(icons::PLUS), "New film").mt(theme::sz(8.)), Act::Make, cx));
        crate::motion::fade_in("films-empty", card).into_any_element()
    }

    /// The films being made, in the order they were asked for.
    fn films_in_progress(&self) -> Vec<InProgress> {
        self.video.making.iter().filter_map(|making| self.film_in_progress(making)).collect()
    }

    /// None for one of a hidden project.
    fn film_in_progress(&self, making: &Making) -> Option<InProgress> {
        let maker = crate::video_ops::maker(&self.state.sessions, making.session.as_deref(), &making.storyboard);
        let asked = making.session.as_deref().and_then(|id| self.state.session(id));
        let here = || self.state.sessions.iter().find(|session| paths::below(&session.worktree, &making.storyboard).is_some());
        let session = maker.or(asked).or_else(here);
        if session.is_some_and(|session| self.state.session_hidden(session)) || self.state.worktree_hidden(&making.storyboard) {
            return None;
        }
        Some(InProgress {
            title: shelf::working_title(maker.map(|session| self.session_title(session)).as_deref(), &making.storyboard),
            project: session.map(|session| session.project_id.clone()),
            stage: if making.waits.is_some() { Stage::YourTurn } else { Stage::Making(making.says().cloned()) },
            chapter: making.chapter,
            maker: maker.map(|session| session.id.clone()),
            job: making.job.clone(),
        })
    }

    fn films_making(&self, i: usize, making: &InProgress, cx: &mut Context<Self>) -> AnyElement {
        let project = making.project.as_deref().and_then(|id| self.state.project(id)).map(|project| project.name.clone());
        // One that waits for the person does not move, and is not stuck: it says whose turn it is.
        let waits = making.stage == Stage::YourTurn;
        let words = if waits { "The storyboard waits for you".to_string() } else { making.stage.words() };
        let chapter = making.chapter.map(|part| format!("Chapter {} of {}", part.number, part.of));
        let line = [chapter, Some(words), project].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let group = SharedString::from(format!("films-making-{i}"));
        let picture = match waits {
            true => ui::picture_box(None, ObjectFit::Cover, 7.).flex().items_center().justify_center().children(making.maker.clone().map(|maker| does(ui::quiet_button(("films-look", i), None, "Look at the storyboard"), Act::Look(maker), cx))),
            false => ui::picture_waits(("films-comes", i), 7.).child(div().absolute().left(theme::sz(8.)).right(theme::sz(8.)).bottom(theme::sz(8.)).child(ui::thin_bar(making.stage.meter()))),
        };
        let stop = does(ui::quiet_icon(("films-cancel", i), icons::STOP, "Stop"), Act::Cancel(making.job.clone()), cx);
        let said = div().flex().items_center().gap(theme::sz(6.)).when(waits, |d| d.child(ui::dot(theme::attention()).flex_none())).child(one_line(line).flex_1());
        let card = card(group, picture, title_row(&making.title, stop.into_any_element()), said);
        match making.maker.clone() {
            Some(maker) => does(ui::reach(card.cursor_pointer()), Act::Look(maker), cx).into_any_element(),
            None => card.into_any_element(),
        }
    }

    /// A film, or a walkthrough with a second edge behind its picture. A click plays the film, and shows
    /// the walkthrough in its tab, where a chapter is picked.
    fn film_card(&self, chapters: &[&Shelved], said: Said, cx: &mut Context<Self>) -> AnyElement {
        let film = &chapters[0].film;
        let shown = chapters.iter().find(|one| one.path.is_some());
        let group = SharedString::from(format!("film-card-{}", film.id));
        let picture = match shown.and_then(|one| self.films.pictures.get(&one.film.id)) {
            Some((_, picture)) => ui::picture_box(Some(picture.clone()), ObjectFit::Cover, 7.),
            None => ui::picture_blank(7.),
        };
        let walkthrough = film.chapter.is_some();
        let length = [shelf::chapters(chapters), Some(answers::length(shelf::seconds(chapters)))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let picture = picture.when(shown.is_some(), |d| d.child(ui::picture_badge(length)).when(!walkthrough, |d| d.child(ui::play_mark(group.clone(), 40.))));
        let behind = |back: f32| div().absolute().top(theme::sz(-back)).left(theme::sz(back * 2.5)).right(theme::sz(back * 2.5)).h(theme::sz(8.)).rounded_t(theme::sz(6.)).border_1().border_color(theme::border_strong()).bg(theme::hover());
        let picture = div().relative().when(walkthrough, |d| d.child(behind(5.)).child(behind(2.5))).child(picture);

        let open = matches!(&self.films.menu, Some(Menu::Film(of)) if *of == film.id);
        let more = ui::opens(ui::quiet_icon(SharedString::from(format!("film-more-{}", film.id)), icons::MORE, "More"), open);
        // It is quiet until the pointer is on its card.
        let more = more.when(!open, |d| d.opacity(0.6).group_hover(group.clone(), |s| s.opacity(1.)));
        let more = ui::below(does(more, Act::Menu(Menu::Film(film.id.clone())), cx), open.then(|| self.films_menu(if walkthrough { 300. } else { 230. }, self.film_card_rows(chapters, cx), cx)), ui::MenuPlace { right: true, up: self.films.up });
        let line = match shown {
            // What a topic was about can be long: then that is cut short, and not the day.
            Some(_) => div().flex().child(one_line(said.subject)).child(quiet(said.rest).flex_none()),
            None => one_line("Its file is gone from Glasscode's folder.".into()),
        };
        let line = div().id("said").child(line).tooltip(ui::tip(said.whole));
        let card = card(group, picture, title_row(&film.title, more.into_any_element()), line);
        match shown {
            Some(_) => does(ui::reach(card.cursor_pointer()), Act::Open(film.id.clone()), cx).into_any_element(),
            None => card.into_any_element(),
        }
    }

    /// The box of the menu that is open: a press anywhere else closes it.
    fn films_menu(&self, width: f32, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        ui::menu("films-menu", width)
            .max_h(theme::sz(360.))
            .overflow_y_scroll()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                // Before the press is felt by what it is on, which may take the keyboard itself.
                this.films_keys_back(window, cx);
                this.films.closed = this.films.menu.take().map(|which| (which, Instant::now()));
                cx.notify();
            }))
            .children(rows)
            .into_any_element()
    }

    /// The projects with films.
    fn films_projects(&self, cx: &mut Context<Self>) -> AnyElement {
        let projects = shelf::projects(self.films_shown().map(|shelved| &shelved.film));
        let lit = self.films.project.as_deref().filter(|chosen| projects.contains(chosen));
        let named = projects.iter().filter_map(|id| self.state.project(id)).map(|project| (Some(project.id.clone()), project.name.clone()));
        let rows = [(None, "All projects".to_string())].into_iter().chain(named).enumerate();
        let rows = rows.map(|(i, (id, name))| does(ui::menu_row(("films-project", i), name, None, id.as_deref() == lit, true), Act::Project(id), cx).into_any_element()).collect();
        self.films_menu(220., rows, cx)
    }

    /// What can be done with a film besides what a click on its card does. Of a walkthrough each chapter
    /// plays from here; what else is done with one is in its tab, or here when it has none.
    fn film_card_rows(&self, chapters: &[&Shelved], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let item = |one: &Shelved, deed: Deed, label: SharedString, cx: &mut Context<Self>| {
            let row = ui::menu_row(SharedString::from(format!("film-do-{deed:?}-{}", one.film.id)), label, None, false, true);
            let row = row.when(deed == Deed::Delete, |d| d.text_color(theme::removed())).when(deed == Deed::CopySmallPath, |d| d.tooltip(ui::tip("GitHub takes files up to 10 MB in a comment. This copy fits.")));
            does(row, Act::Do(one.film.id.clone(), deed), cx).into_any_element()
        };
        let first = chapters[0];
        let session = self.film_opens(&first.film).is_some();
        let mut rows = Vec::new();
        if first.film.chapter.is_none() {
            for deed in first.deeds(session) {
                if deed == Deed::Delete && !rows.is_empty() {
                    rows.push(ui::menu_line().into_any_element());
                }
                rows.push(item(first, deed, deed.label().into(), cx));
            }
            return rows;
        }
        let number = |one: &Shelved| one.film.chapter.as_ref().map(|chapter| chapter.number).unwrap_or_default();
        rows.push(ui::menu_title("Play").into_any_element());
        for one in chapters {
            let there = one.path.is_some();
            let note = if there { answers::length(one.film.seconds) } else { "file is gone".into() };
            let row = ui::menu_row(SharedString::from(format!("film-chapter-{}", one.film.id)), format!("{}. {}", number(one), one.film.title), Some(note.into()), false, there);
            rows.push(if there { does(row, Act::Do(one.film.id.clone(), Deed::Play), cx).into_any_element() } else { row.into_any_element() });
        }
        rows.push(ui::menu_line().into_any_element());
        let shown = chapters.iter().find(|one| one.path.is_some());
        rows.extend(shown.map(|one| item(one, Deed::ShowInFolder, Deed::ShowInFolder.label().into(), cx)));
        if session {
            rows.push(item(first, Deed::OpenSession, Deed::OpenSession.label().into(), cx));
        }
        let has_tab = shown.is_some() && self.film_place(&first.film).is_some();
        if !has_tab {
            for one in chapters {
                let alone = one.deeds(false).into_iter().filter(|deed| matches!(deed, Deed::CopyPath | Deed::CopySmallPath | Deed::SaveCopy | Deed::Delete));
                rows.push(ui::menu_line().into_any_element());
                rows.push(ui::menu_title(format!("Chapter {}", number(one))).into_any_element());
                rows.extend(alone.map(|deed| item(one, deed, deed.label().into(), cx)));
            }
        }
        rows
    }
}

/// What a card says of its film: what it is about with the project and the day after it, and all of it
/// for the one who rests on it.
struct Said {
    subject: String,
    rest: String,
    whole: String,
}

/// A film being made, as its card shows it.
struct InProgress {
    title: String,
    project: Option<String>,
    stage: Stage,
    chapter: Option<Part>,
    /// The film session, when one makes it.
    maker: Option<String>,
    job: Arc<Job>,
}

// ----- the look ------------------------------------------------------------------------------------

fn glass_panel() -> Div {
    backdrop::glass(theme::sz(12.)).when(theme::is_light(), |d| d.shadow_md())
}

/// A card: its picture, its name with a button at its end, and one line. All cards have one height.
fn card(group: SharedString, picture: impl IntoElement, title: Div, line: impl IntoElement) -> Stateful<Div> {
    let words = div().flex().flex_col().px(theme::sz(4.)).pt(theme::sz(6.)).pb(theme::sz(2.)).child(title).child(line);
    glass_panel().id(group.clone()).group(group).flex().flex_col().min_w_0().p(theme::sz(8.)).border_1().border_color(gpui::transparent_black()).child(picture).child(words)
}

/// The name of a card, on one line, and its button.
fn title_row(title: &str, button: AnyElement) -> Div {
    let title = div().flex_1().min_w_0().text_size(theme::sz(13.5)).line_height(theme::sz(18.)).font_weight(FontWeight::MEDIUM).text_color(theme::text()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title.to_string());
    div().flex().items_center().gap(theme::sz(4.)).mr(theme::sz(-4.)).child(title).child(button)
}

fn one_line(words: String) -> Div {
    quiet(words).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
}

/// "The cache that lied · 1:07", and of a walkthrough "· 3 chapters · 8:12". The title is cut short
/// where there is no room.
fn film_name(card: &[&Shelved]) -> Div {
    let title = card.first().map(|one| one.film.title.clone()).unwrap_or_default();
    let title = div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text()).font_weight(FontWeight::MEDIUM).child(title);
    let rest = [shelf::chapters(card), Some(answers::length(shelf::seconds(card)))].into_iter().flatten().map(|part| format!("· {part}")).collect::<Vec<_>>().join(" ");
    div().flex().min_w_0().items_center().gap(theme::sz(6.)).child(title).child(div().flex_none().child(rest))
}

/// What the button of a film says that [`Workspace::film_show`] shows.
fn show_word(film: &Film) -> &'static str {
    if film.chapter.is_some() { "Pick a chapter" } else { Deed::Play.label() }
}

/// A strip over a session, as high as the session's own header: `mark`, what it says, then room for
/// one thing to do and for what puts it away.
pub(crate) fn strip_line(mark: impl IntoElement, says: Div) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sz(4.))
        .h(theme::sz(42.))
        .pl(theme::sz(14.))
        .pr(theme::sz(8.))
        .border_b_1()
        .border_color(theme::border())
        .text_size(theme::sz(12.5))
        .text_color(theme::card_soft_text())
        .child(mark)
        .child(says.flex_1().pl(theme::sz(6.)).pr(theme::sz(4.)))
}

/// The ✕ of a strip.
pub(crate) fn put_away_button(id: &'static str, tip: &'static str) -> Stateful<Div> {
    ui::quiet_icon(id, icons::CLOSE, tip)
}

// ----- the hook --------------------------------------------------------------------------------------

/// `GLASSCODE_DEBUG_OPEN=films[:<state>][:<theme>][:<scale>]` (a debug build): the page in one of its
/// states, to look at. Without a state it shows the films there are. The made-up films are written
/// to `GLASSCODE_HOME` and read as real ones are: without one of its own the hook does nothing.
///
/// The states: `some`, `chapters` (a walkthrough, and one that is unfinished), `rendering`,
/// `waiting` (a storyboard the person is to look at), `missing` (the file of the newest is gone), `menu`, `projects`,
/// `nothing` (a search that finds none), `delete`, `last` (the only film of an open session),
/// `strip` (over the session on screen; `strip-chapters` of a walkthrough), `missed` ("Catch me up",
/// which goes before it), `pr` (with `GLASSCODE_DEBUG_RIGHT_TAB=pr:sample`: the film of
/// that pull request), `popup` ("Film ready", by the way a real one takes) and `here` (the same for
/// the film of the session on screen, which the window says itself while it is in front).
#[cfg(debug_assertions)]
mod hook {
    use std::time::Duration;

    use super::*;
    use glasscode_core::model::FilmRef;
    use glasscode_core::video::films::{Chapter, Films, Length, Subject, SubjectKind};
    use glasscode_core::video::first_look::Shown;

    const MAKER: &str = "film-of-the-films-hook";

    impl Workspace {
        pub(crate) fn open_films_hook(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
            if std::env::var_os("GLASSCODE_HOME").is_none() {
                return log::warn!("the films hook needs a GLASSCODE_HOME of its own");
            }
            let (choice, scale, state) = crate::palette_ui::parse_hook(mode);
            if choice.is_some() || scale.is_some() {
                self.set_appearance(|a| (a.theme, a.scale) = (choice.unwrap_or(a.theme), scale.unwrap_or(a.scale)), cx);
            }
            if !matches!(state.as_str(), "strip" | "strip-chapters" | "missed" | "pr" | "popup" | "here") {
                self.show_films(cx);
            }
            if state.is_empty() {
                return;
            }
            let (session, project) = self.active_session().map(|session| (session.id.clone(), session.project_id.clone())).unwrap_or_default();
            cx.spawn_in(window, async move |this, cx| {
                // The window is up.
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let what = state.clone();
                let films = cx.background_spawn(async move { made_up(&what, &session, &project) }).await;
                let _ = this.update_in(cx, |ws, _, cx| ws.films_look(cx));
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update_in(cx, |ws, window, cx| ws.films_hook_state(&state, films, window, cx));
            })
            .detach();
        }

        fn films_hook_state(&mut self, state: &str, films: Vec<Film>, window: &mut Window, cx: &mut Context<Self>) {
            let Some(newest) = films.last() else { return };
            if matches!(state, "rendering" | "waiting" | "last")
                && let Some(about) = self.active_session().cloned()
            {
                let film = FilmRef { folder: "the-stale-price".into(), subject: newest.subject.clone(), request: String::new(), session: Some(about.id.clone()), length: Length::Standard, voice: None, storyboard_first: false, storyboard_waived: false };
                self.state.sessions.push(Session { id: MAKER.into(), title: "Show me how: Why the shop showed the old price".into(), agent_session_id: None, film: Some(film), ..about.clone() });
                if state != "last" {
                    let folder = about.worktree.join(glasscode_core::video::storyboard::FOLDER);
                    for (folder, step, words) in [(folder.join("the-stale-price"), 2, "drawing the film, 41%"), (folder.join("how-orders-are-paid"), 1, "waiting for another film")] {
                        let job = Job::new();
                        job.step(step, 3, words);
                        self.video.begin(folder.join("storyboard.json"), None, job);
                    }
                    self.video.making.iter_mut().for_each(|making| making.progress = making.job.progress());
                    if state == "waiting" {
                        (self.video.making[0].waits, self.video.making[0].chapter) = (Some(Shown { seconds: 67., sheet: "sheet.png".into() }), Some(Part { number: 2, of: 3 }));
                    }
                }
            }
            match state {
                "menu" => self.films.menu = Some(Menu::Film(newest.id.clone())),
                "missed" => self.catch_up_hook(cx),
                "projects" => self.films.menu = Some(Menu::Projects),
                "nothing" => self.films.query.update(cx, |query, cx| query.set_text("relay", cx)),
                "delete" | "last" => self.film_do(&newest.id, Deed::Delete, window, cx),
                "here" => self.film_is_ready(newest, newest.title.clone(), cx),
                "popup" => films.iter().filter(|film| film.session.is_none()).next_back().into_iter().for_each(|film| self.film_is_ready(film, film.title.clone(), cx)),
                _ => {}
            }
            cx.notify();
        }
    }

    /// Films as the engine would have left them, oldest first: about `session` of `project`.
    fn made_up(state: &str, session: &str, project: &str) -> Vec<Film> {
        let films = Films::at(&paths::root());
        let now = glasscode_core::clock::now_ms() / 1000;
        let film = |id: &str, title: &str, kind: SubjectKind, reference: &str, days: u64, seconds: f64| Film {
            id: id.into(),
            title: title.into(),
            teaches: "Two clocks disagree about when an answer is old.".into(),
            subject: Subject { kind, reference: reference.into() },
            request: String::new(),
            project: Some(project.into()),
            session: None,
            film_session: None,
            length: Length::of(seconds),
            seconds,
            bytes: 3_100_000,
            voice: "system".into(),
            draft: false,
            chapter: None,
            created: now - days * 86_400,
        };
        let mut all = vec![
            film("how-a-price-travels", "How a price travels from the import to the page", SubjectKind::Topic, "how does a price get to the page?", 400, 118.),
            Film { project: None, ..film("what-a-lease-is", "What a lease is", SubjectKind::Topic, "What a lease is", 40, 31.) },
            film("the-branch-that-waits", "The branch that waits for its data, and why nobody saw that it did", SubjectKind::Branch, "feat/cache", 9, 64.),
            film("keep-the-prices", "Keep the prices for an hour, not for a day", SubjectKind::PullRequest, "acme/app#42", 1, 92.),
            Film { session: Some(session.into()), film_session: Some(MAKER.into()), ..film("the-cache-that-lied", "The cache that lied", SubjectKind::Session, session, 0, 67.) },
        ];
        if state == "last" {
            all.drain(..3);
        }
        if state.ends_with("chapters") {
            let part = |id: &str, title: &str, group: &str, number: u32, of: u32, seconds: f64| Film { chapter: Some(Chapter { group: group.into(), number, of }), session: Some(session.into()), film_session: Some(format!("film-of-{group}")), ..film(id, title, SubjectKind::Session, session, 0, seconds) };
            all.truncate(3);
            all.push(Film { request: "orders".into(), ..part("orders-1", "What an order goes through", "orders", 1, 3, 201.) });
            all.push(part("cache-1", "The cache that lied", "cache", 1, 3, 184.));
            all.push(part("cache-2", "How the cache forgets, and why it did not when it had to", "cache", 2, 3, 161.));
            all.push(part("cache-3", "Two clocks, one hour apart", "cache", 3, 3, 147.));
        }
        let write = || -> anyhow::Result<()> {
            std::fs::create_dir_all(&films.dir)?;
            for (i, film) in all.iter().enumerate() {
                std::fs::write(films.film(&film.id), "no film")?;
                if film.subject.kind == SubjectKind::PullRequest {
                    std::fs::write(films.small(&film.id), "no film")?;
                }
                // One without a picture.
                if i != 1 {
                    crate::video_tab::hook::scenes(1 + i as u32 % 3, 1 + i as u32 % 2).save(films.picture(&film.id))?;
                }
                films.add(film.clone())?;
            }
            if state == "missing" {
                std::fs::remove_file(films.film("the-cache-that-lied"))?;
            }
            Ok(())
        };
        if let Err(error) = write() {
            log::warn!("the films hook could not write its films: {error:#}");
        }
        all
    }
}

#[cfg(not(debug_assertions))]
impl Workspace {
    pub(crate) fn open_films_hook(&mut self, _: &str, _: &mut Window, _: &mut Context<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_cards_stand_in_a_row_as_fit() {
        assert_eq!(columns(MAX_WIDTH - 2. * MARGIN), 3);
        assert_eq!([columns(480.), columns(300.), columns(60.), columns(5_000.)], [2, 1, 1, 4]);
        // Never narrower than a card needs, but for one that has the row to itself.
        for room in 220..1_300 {
            let count = f32::from(columns(room as f32));
            assert!((room as f32 - GAP * (count - 1.)) / count >= CARD - 0.01, "{room}");
        }
    }
}
