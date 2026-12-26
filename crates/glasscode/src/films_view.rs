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

use glasscode_core::model::{Session, pr_ref};
use glasscode_core::ops::job::Job;
use glasscode_core::video::answers;
use glasscode_core::video::films::{Film, Part};
use glasscode_core::video::shelf::{self, Deed, Look, Shelved};
use glasscode_core::video::tab::{Stage, Stamp};
use glasscode_core::{day, paths};
use gpui::{AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, FontWeight, ObjectFit, Pixels, Point, RenderImage, SharedString, Stateful, Window, anchored, deferred, div, img, prelude::*};
use serde_json::json;

use crate::backdrop;
use crate::center::Center;
use crate::icons;
use crate::shell::View;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::tickets_view::{control, search_field};
use crate::ui;
use crate::video_ops::Making;
use crate::video_tab::{quiet, to_image};
use crate::workspace::Workspace;

/// The width of the page's column at 100 %, as on the Pull requests page.
const MAX_WIDTH: f32 = 960.;
const MARGIN: f32 = 20.;
const GAP: f32 = 14.;
/// The least width of a card; as many stand in a row as fit.
const CARD: f32 = 230.;
/// Below this room the search field and the projects have a line of their own.
const NARROW: f32 = 620.;
/// The most of a picture that is kept, in pixels a side: a card is never wider than this at 130 %.
const PIXELS: u32 = 640;

// ----- the model ---------------------------------------------------------------------------------

/// The list that is open over the page.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Menu {
    Projects,
    /// What else can be done with this film.
    Film(String),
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
    /// Show the storyboard that waits for the person: the tab of this film session.
    Look(String),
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
    menu: Option<(Menu, Point<Pixels>)>,
    /// The press outside a list that closed it: it may be on the list's own button.
    closed: Option<(Menu, Point<Pixels>)>,
    /// The film sessions whose turn "Film ready" told of: their "finished" would say it again.
    pub(crate) told: HashSet<String>,
}

impl FilmsPage {
    pub fn new(cx: &mut Context<Workspace>) -> FilmsPage {
        let query = cx.new(|cx| TextInput::new("Search", cx));
        cx.subscribe(&query, |_: &mut Workspace, query, event: &InputEvent, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Cancel => query.update(cx, |query, cx| query.set_text("", cx)),
            InputEvent::Submit => {}
        })
        .detach();
        FilmsPage { list: Vec::new(), known: false, error: None, pictures: HashMap::new(), asked: Default::default(), look: 0, query, project: None, keys: false, menu: None, closed: None, told: HashSet::new() }
    }

    fn get(&self, id: &str) -> Option<&Shelved> {
        self.list.iter().find(|shelved| shelved.film.id == id)
    }
}

/// How many cards stand in a row of `room`.
fn columns(room: f32) -> u16 {
    ((room + GAP) / (CARD + GAP)).floor().clamp(1., 4.) as u16
}

/// `element` does `act`.
fn does(element: Stateful<Div>, act: Act, cx: &mut Context<Workspace>) -> Stateful<Div> {
    element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
        cx.stop_propagation();
        this.films_act(act.clone(), event, window, cx)
    }))
}

impl Workspace {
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
            let drawn = cx.background_spawn(async move {
                let picture = shelf::picture(&paths::root(), &film, None)?;
                Some((picture.stamp, to_image(&picture.bytes?, PIXELS)?))
            });
            let Some(drawn) = drawn.await else { return };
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
        let (menu, closed) = (self.films.menu.take(), self.films.closed.take());
        match act {
            Act::Make => self.open_film_form(window, cx),
            Act::Menu(which) => {
                let press = match event {
                    ClickEvent::Mouse(click) => Some(click.down.position),
                    _ => None,
                };
                let was_open = menu.is_some_and(|(open, _)| open == which) || closed.is_some_and(|(open, at)| open == which && Some(at) == press);
                self.films.menu = (!was_open).then(|| (which, event.position()));
            }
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

    /// "▶ The cache that lied · 1:07 · Play · Show in folder · ✕" over the session the film came
    /// from and over the one that made it. It is the app's, and no part of what was said there. A
    /// walkthrough has a ▶ for each chapter.
    pub(crate) fn film_strip(&self, session: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = shelf::strip(&self.films.list, session, &self.state.film_strips_dismissed)?;
        let first = &card.first()?.film;
        let plays: Vec<_> = card.iter().map(|one| does(play_word(&one.film, |label| small_word(SharedString::from(format!("film-strip-play-{}", one.film.id)), label)), Act::Do(one.film.id.clone(), Deed::Play), cx)).collect();
        let folder = does(small_word("film-strip-folder", Deed::ShowInFolder.label()), Act::Do(first.id.clone(), Deed::ShowInFolder), cx);
        let away = put_away_button("film-strip-away", "Put it away. The film stays on the Films page.");
        let strip = strip_line(film_name(&card)).children(plays).child(folder).child(does(away, Act::PutAway(card.iter().map(|one| one.film.id.clone()).collect()), cx));
        Some(strip.into_any_element())
    }

    /// The film of a pull request, for the card of its tab. It has no ✕: it is not in the way there,
    /// and it is where the film is found once its strip was put away.
    pub(crate) fn film_of_pull_request(&self, repo: &str, number: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = shelf::of_pull_request(&self.films.list, &pr_ref(repo, number))?;
        let film = &card.first()?.film;
        let word = |deed: Deed, id: &'static str, cx: &mut Context<Self>| does(ui::pill(id, deed.label()), Act::Do(film.id.clone(), deed), cx);
        let plays: Vec<_> = card.iter().map(|one| does(play_word(&one.film, |label| ui::pill(SharedString::from(format!("gh-film-play-{}", one.film.id)), label)), Act::Do(one.film.id.clone(), Deed::Play), cx)).collect();
        // Of a walkthrough, the menu of each chapter on the Films page has its own.
        let small = (card.len() == 1 && card[0].small.is_some()).then(|| word(Deed::CopySmallPath, "gh-film-small", cx).tooltip(ui::tip("GitHub takes files up to 10 MB in a comment. This copy fits.")));
        let name = div().flex().items_center().gap(theme::sz(8.)).text_size(theme::sz(12.5)).text_color(theme::muted()).child(icons::icon(icons::FILM, theme::sz(14.), theme::sz(14.), theme::text_soft())).child(film_name(&card));
        let words = div().flex().flex_wrap().gap(theme::sz(6.)).children(plays).child(word(Deed::ShowInFolder, "gh-film-folder", cx)).children(small);
        Some(div().flex().flex_col().gap(theme::sz(8.)).mt_1().pt_2().border_t_1().border_color(theme::border()).child(name).child(words).into_any_element())
    }

    // ----- the page -----------------------------------------------------------------------------------

    pub fn render_films(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            let mut cards: Vec<AnyElement> = making.iter().filter(|making| look.takes_project(making.project.as_deref()) && look.takes_words(&[&making.title])).enumerate().map(|(i, making)| self.films_making(i, making, cx)).collect();
            for card in shelf::cards(&self.films.list).into_iter().filter(|card| self.film_shows(card[0])) {
                let film = &card[0].film;
                let project = film.project.as_deref().and_then(|id| self.state.project(id)).map(|project| project.name.as_str());
                let session = self.state.session(&film.subject.reference).map(|session| self.session_title(session));
                let subject = shelf::subject(film, session.as_deref());
                if look.takes(&card, project.unwrap_or_default(), &subject) {
                    cards.push(self.film_card(&card, subject, shelf::facts(&card, project, today), cx));
                }
            }
            if cards.is_empty() {
                glass_panel()
                    .flex()
                    .items_center()
                    .gap(theme::sz(12.))
                    .px(theme::sz(14.))
                    .py(theme::sz(12.))
                    .child(div().flex_1().min_w_0().text_color(theme::text_soft()).child(if words.trim().is_empty() { "No film here.".to_string() } else { format!("No film has “{}” in it.", words.trim()) }))
                    .child(does(ui::button("films-all", "Show all films"), Act::ShowAll, cx))
                    .into_any_element()
            } else {
                div().grid().grid_cols(columns(room)).gap(theme::sz(GAP)).children(cards).into_any_element()
            }
        };
        let header = self.films_header(any, room < NARROW, project.as_deref(), window, cx);
        let page = div().flex().flex_col().gap(theme::sz(GAP)).w_full().max_w(theme::sz(MAX_WIDTH)).px(theme::sz(MARGIN)).pt(theme::sz(16.)).pb(theme::sz(24.)).child(header).child(body);
        let menu = self.films.menu.clone().and_then(|(which, at)| self.films_menu(which, at, cx));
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
            .child(layer)
            .child(ui::scroll_area("films-scroll", &scroll, div().flex().justify_center().w_full().child(page)))
            .children(menu)
            .into_any_element()
    }

    /// The page's name, the search and the projects while there is a film, and "Make a film…".
    fn films_header(&self, any: bool, narrow: bool, project: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = |project: &str| self.state.project(project).map(|project| project.name.clone());
        let find = any.then(|| {
            let query = self.films.query.clone();
            let focused = query.read(cx).focus_handle_clone().is_focused(window);
            let projects = control()
                .id("films-project")
                .gap(theme::sz(7.))
                .px(theme::sz(10.))
                .flex_none()
                .max_w(theme::sz(200.))
                .cursor_pointer()
                .hover(|s| s.border_color(theme::faint()))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(project.and_then(name).unwrap_or_else(|| "All projects".into())))
                .child(icons::icon(icons::CHEVRON_DOWN, theme::sz(12.), theme::sz(12.), theme::faint()));
            let search = search_field(query, focused).flex_1().min_w(theme::sz(120.)).when(!narrow, |d| d.max_w(theme::sz(260.)));
            div().flex().flex_1().min_w_0().items_center().justify_end().gap(theme::sz(8.)).child(search).child(does(projects, Act::Menu(Menu::Projects), cx))
        });
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(10.))
            .child(icons::icon(icons::FILM, theme::sz(18.), theme::sz(18.), theme::text_soft()))
            .child(div().text_size(theme::sz(17.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child("Films"));
        let make = does(ui::button("films-make", "Make a film…").flex_none(), Act::Make, cx);
        let line = div().flex().items_center().gap(theme::sz(10.)).min_h(theme::sz(32.)).child(title);
        let panel = glass_panel().flex().flex_none().flex_col().gap(theme::sz(10.)).px(theme::sz(14.)).py(theme::sz(10.));
        match find {
            Some(find) if narrow => panel.child(line.child(div().flex_1()).child(make)).child(find),
            Some(find) => panel.child(line.child(find).child(make)),
            // The empty page has its own, in the middle.
            None => panel.child(line),
        }
        .into_any_element()
    }

    /// No film was made yet: what one is, and where to ask for it.
    fn films_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let card = glass_panel()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::sz(10.))
            .px(theme::sz(24.))
            .py(theme::sz(44.))
            .child(icons::icon(icons::FILM, theme::sz(30.), theme::sz(30.), theme::text_soft()))
            .child(div().text_size(theme::sz(15.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).child("No films yet"))
            .child(quiet("A film is a short cartoon with a voice. It explains what a session did, what a pull request changes, or anything you ask about your code.").max_w(theme::sz(440.)).text_center())
            .child(quiet("Ask for one here, with “Show me how…” in the menu of a session or a worktree, or with ▶ on a pull request.").max_w(theme::sz(440.)).text_center())
            .child(does(ui::primary_button("films-first", "Make a film…").mt(theme::sz(6.)), Act::Make, cx));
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
            stage: if making.waits.is_some() { Stage::YourTurn } else { Stage::Making(making.progress.clone()) },
            chapter: making.chapter,
            maker: maker.map(|session| session.id.clone()),
            job: making.job.clone(),
        })
    }

    fn films_making(&self, i: usize, making: &InProgress, cx: &mut Context<Self>) -> AnyElement {
        let project = making.project.as_deref().and_then(|id| self.state.project(id)).map(|project| project.name.clone());
        // One that waits for the person does not move, and is not stuck: it says whose turn it is.
        let waits = making.stage == Stage::YourTurn;
        let words = if waits { "Waits for you to look at the storyboard".to_string() } else { making.stage.words() };
        let words = match making.chapter {
            Some(part) => format!("Chapter {} of {} · {words}", part.number, part.of),
            None => words,
        };
        let meter = (!waits).then(|| div().flex().w_full().pt(theme::sz(4.)).px(theme::sz(4.)).child(ui::meter(making.stage.meter().unwrap_or(0.), false)));
        let look = making.maker.clone().filter(|_| waits).map(|maker| does(ui::primary_button(("films-look", i), "Look at it"), Act::Look(maker), cx));
        card(("films-making", i), blank())
            .child(title_line(&making.title))
            .child(quiet(words).px(theme::sz(4.)))
            .children(project.map(one_line))
            .children(meter)
            .child(foot().children(look).child(does(ui::button(("films-cancel", i), "Cancel"), Act::Cancel(making.job.clone()), cx)))
            .into_any_element()
    }

    /// A film, or a walkthrough with its chapters.
    fn film_card(&self, chapters: &[&Shelved], subject: String, facts: String, cx: &mut Context<Self>) -> AnyElement {
        if chapters[0].film.chapter.is_some() {
            return self.film_walkthrough(chapters, subject, facts, cx);
        }
        let shelved = chapters[0];
        let film = &shelved.film;
        let id = |part: &str| SharedString::from(format!("film-{part}-{}", film.id));
        let there = shelved.path.is_some();
        let card = card(id("card"), self.film_card_picture(shelved, cx)).child(title_line(&film.title)).child(one_line(subject)).child(one_line(facts));
        // An open menu starts at the pointer, where the button's tip would cover its first line.
        let open = matches!(&self.films.menu, Some((Menu::Film(of), _)) if *of == film.id);
        let card = match there {
            true => card.child(
                foot()
                    .child(does(ui::button_with_icon(id("play"), icons::PLAY, Some("Play")), Act::Do(film.id.clone(), Deed::Play), cx))
                    .child(div().flex_1())
                    .child(does(ui::button_with_icon(id("more"), icons::MORE, None).when(!open, |b| b.tooltip(ui::tip("More"))), Act::Menu(Menu::Film(film.id.clone())), cx)),
            ),
            false => card
                .child(quiet("Its file is gone from Glasscode's folder.").px(theme::sz(4.)).text_color(theme::text()))
                .child(foot().child(does(ui::button(id("delete"), Deed::Delete.label()), Act::Do(film.id.clone(), Deed::Delete), cx))),
        };
        card.into_any_element()
    }

    /// The picture on a card: a click plays the film.
    fn film_card_picture(&self, shelved: &Shelved, cx: &mut Context<Self>) -> AnyElement {
        let film = &shelved.film;
        let there = shelved.path.is_some();
        let picture = match self.films.pictures.get(&film.id) {
            Some((_, image)) if there => frame().child(img(image.clone()).size_full().rounded(theme::sz(7.)).object_fit(ObjectFit::Cover)),
            _ => blank(),
        };
        match there {
            true => does(picture.id(SharedString::from(format!("film-picture-{}", film.id))).cursor_pointer().hover(|s| s.opacity(0.9)), Act::Do(film.id.clone(), Deed::Play), cx).into_any_element(),
            false => picture.into_any_element(),
        }
    }

    /// A walkthrough: named by its first chapter, with a line for each. What else can be done with a
    /// chapter is in the menu of its line.
    fn film_walkthrough(&self, chapters: &[&Shelved], subject: String, facts: String, cx: &mut Context<Self>) -> AnyElement {
        let first = chapters.iter().find(|one| one.path.is_some()).unwrap_or(&chapters[0]);
        let lines: Vec<_> = chapters.iter().map(|one| self.film_chapter_line(one, cx)).collect();
        card(SharedString::from(format!("film-card-{}", first.film.id)), self.film_card_picture(first, cx))
            .child(title_line(&chapters[0].film.title))
            .child(one_line(subject))
            .child(one_line(facts))
            .child(div().flex().flex_col().pt(theme::sz(4.)).children(lines))
            .into_any_element()
    }

    /// "▶ 2. How the cache forgets · 2:41 · …": a click on it plays the chapter.
    fn film_chapter_line(&self, one: &Shelved, cx: &mut Context<Self>) -> Div {
        let film = &one.film;
        let id = |part: &str| SharedString::from(format!("film-chapter-{part}-{}", film.id));
        let number = film.chapter.as_ref().map(|chapter| chapter.number).unwrap_or_default();
        let there = one.path.is_some();
        let color = if there { theme::text() } else { theme::faint() };
        let title = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{number}. {}", film.title));
        let length = if there { answers::length(film.seconds) } else { "file is gone".into() };
        let line = div()
            .id(id("line"))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(theme::sz(6.))
            .h(theme::sz(26.))
            .px(theme::sz(4.))
            .rounded(theme::sz(6.))
            .text_size(theme::sz(12.))
            .text_color(color)
            .child(icons::icon(icons::PLAY, theme::sz(10.), theme::sz(10.), if there { theme::text_soft() } else { theme::faint() }))
            .child(title)
            .child(div().flex_none().text_color(theme::card_soft_text()).child(length));
        let line = if there { does(line.cursor_pointer().hover(|s| s.bg(theme::hover())), Act::Do(film.id.clone(), Deed::Play), cx) } else { line };
        let open = matches!(&self.films.menu, Some((Menu::Film(of), _)) if *of == film.id);
        let more = div()
            .id(id("more"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::sz(24.))
            .rounded(theme::sz(6.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover()))
            .when(!open, |d| d.tooltip(ui::tip("More")))
            .child(icons::icon(icons::MORE, theme::sz(13.), theme::sz(13.), theme::text_soft()));
        div().flex().items_center().gap(theme::sz(2.)).child(line).child(does(more, Act::Menu(Menu::Film(film.id.clone())), cx))
    }

    /// The list that is open: the projects with films, or what else can be done with a film.
    fn films_menu(&self, which: Menu, at: Point<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = |id: SharedString, label: String, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(theme::sz(10.))
                .h(theme::sz(28.))
                .px_2p5()
                .rounded_md()
                .cursor_pointer()
                .text_size(theme::sz(12.5))
                .text_color(theme::text())
                .hover(|s| s.bg(theme::hover()))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                .when(on, |d| d.child(icons::icon(icons::CHECK, theme::sz(13.), theme::sz(13.), theme::accent())))
        };
        let rows: Vec<Stateful<Div>> = match which {
            Menu::Projects => {
                let chosen = self.films.project.as_deref();
                let projects = shelf::projects(self.films_shown().map(|shelved| &shelved.film));
                let lit = chosen.filter(|chosen| projects.contains(chosen));
                let named = projects.iter().filter_map(|id| self.state.project(id)).map(|project| (Some(project.id.clone()), project.name.clone()));
                [(None, "All projects".to_string())].into_iter().chain(named).enumerate().map(|(i, (id, name))| does(row(format!("films-project-{i}").into(), name, id.as_deref() == lit), Act::Project(id), cx)).collect()
            }
            Menu::Film(id) => {
                let shelved = self.films.get(&id)?;
                // Play is on the card itself.
                let deeds = shelved.deeds(self.film_opens(&shelved.film).is_some()).into_iter().filter(|deed| *deed != Deed::Play);
                let item = |deed: Deed| row(format!("film-do-{deed:?}").into(), deed.label().into(), false).when(deed == Deed::Delete, |d| d.text_color(theme::removed()));
                deeds.map(|deed| does(item(deed), Act::Do(id.clone(), deed), cx)).collect()
            }
        };
        let list = div()
            .id("films-menu")
            .occlude()
            .min_w(theme::sz(190.))
            .max_w(theme::sz(320.))
            .max_h(theme::sz(320.))
            .overflow_y_scroll()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(theme::border_strong())
            .bg(theme::dialog())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.films.closed = this.films.menu.take().map(|(which, _)| (which, event.position));
                cx.notify();
            }))
            .children(rows);
        Some(deferred(anchored().position(at).snap_to_window_with_margin(theme::sz(8.)).child(list)).with_priority(4).into_any_element())
    }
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

/// A card: its picture, then what is said of it. Cards in a row have one height.
fn card(id: impl Into<gpui::ElementId>, picture: impl IntoElement) -> Stateful<Div> {
    glass_panel().id(id).flex().flex_col().min_w_0().gap(theme::sz(4.)).p(theme::sz(8.)).child(picture)
}

/// The place of a picture.
fn frame() -> Div {
    div().w_full().aspect_ratio(16. / 9.).mb(theme::sz(4.)).rounded(theme::sz(7.)).bg(theme::tint())
}

/// A film without a picture: one being made, one whose picture was not drawn, or one that is gone.
fn blank() -> Div {
    frame().flex().items_center().justify_center().child(icons::icon(icons::FILM, theme::sz(26.), theme::sz(26.), theme::faint()))
}

fn title_line(title: &str) -> Div {
    div().px(theme::sz(4.)).text_size(theme::sz(13.5)).line_height(theme::sz(18.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()).overflow_hidden().text_ellipsis().line_clamp(2).child(title.to_string())
}

fn one_line(words: String) -> Div {
    quiet(words).px(theme::sz(4.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
}

/// The buttons at the foot of a card, on one line over a row of cards.
fn foot() -> Div {
    div().flex().flex_1().items_end().gap(theme::sz(6.)).pt(theme::sz(6.)).px(theme::sz(2.)).pb(theme::sz(2.))
}

/// "The cache that lied · 1:07", and of a walkthrough "· 3 chapters · 8:12". The title is cut short
/// where there is no room.
fn film_name(card: &[&Shelved]) -> Div {
    let title = card.first().map(|one| one.film.title.clone()).unwrap_or_default();
    let title = div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::text()).font_weight(FontWeight::MEDIUM).child(title);
    let rest = [shelf::chapters(card), Some(answers::length(shelf::seconds(card)))].into_iter().flatten().map(|part| format!("· {part}")).collect::<Vec<_>>().join(" ");
    div().flex().min_w_0().items_center().gap(theme::sz(6.)).child(title).child(div().flex_none().child(rest))
}

/// "Play", or of a chapter "▶ 2" with its title in the tip. `button` makes it from the label.
fn play_word(film: &Film, button: impl FnOnce(String) -> Stateful<Div>) -> Stateful<Div> {
    match &film.chapter {
        Some(chapter) => button(format!("▶ {}", chapter.number)).tooltip(ui::tip(format!("Play {}: {}", chapter.part().words(), film.title))),
        None => button(Deed::Play.label().into()),
    }
}

/// A strip over a session: what it says, then room for its words that do something.
pub(crate) fn strip_line(says: Div) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sz(8.))
        .px(theme::sz(14.))
        .py(theme::sz(5.))
        .border_b_1()
        .border_color(theme::border())
        .text_size(theme::sz(11.5))
        .text_color(theme::card_soft_text())
        .child(icons::icon(icons::FILM, theme::sz(13.), theme::sz(13.), theme::text_soft()))
        .child(says)
        .child(div().flex_1())
}

/// The ✕ of a strip.
pub(crate) fn put_away_button(id: &'static str, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(theme::sz(20.))
        .rounded(theme::sz(5.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::tint()))
        .tooltip(ui::tip(tip))
        .child(icons::icon(icons::CLOSE, theme::sz(9.), theme::sz(9.), theme::card_soft_text()))
}

/// A quiet word of a strip that does something.
pub(crate) fn small_word(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(theme::sz(7.))
        .py(theme::sz(2.))
        .rounded(theme::sz(5.))
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text())
        .cursor_pointer()
        .hover(|s| s.bg(theme::tint()))
        .child(label.into())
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
            let at = |x: f32, y: f32| gpui::point(theme::sz(x), theme::sz(y));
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
                "menu" => self.films.menu = Some((Menu::Film(newest.id.clone()), at(520., 380.))),
                "missed" => self.catch_up_hook(cx),
                "projects" => self.films.menu = Some((Menu::Projects, at(700., 110.))),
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
            let part = |id: &str, title: &str, group: &str, number: u32, of: u32, seconds: f64| Film { chapter: Some(Chapter { group: group.into(), number, of }), session: Some(session.into()), ..film(id, title, SubjectKind::Session, session, 0, seconds) };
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
        for room in 230..920 {
            let count = f32::from(columns(room as f32));
            assert!((room as f32 - GAP * (count - 1.)) / count >= CARD - 0.01, "{room}");
        }
    }
}
