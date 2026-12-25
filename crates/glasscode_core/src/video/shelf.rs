//! What the window shows of the films on this computer (docs/show-me-how-design.md, 6.2 and 6.7):
//! the Films page with its search and its projects, what can be done with one film, and which film
//! a session and a pull request speak of. The app reads the list with [`read`] in the background,
//! keeps the answer, and asks the other functions while it draws.
//!
//! - **A film whose file is gone stays in the list**, as its line does, and can only be deleted. No
//!   session and no pull request speaks of one: there is nothing to play.
//! - **A session speaks of its newest film only.** Once that strip is put away the older films do
//!   not come after it; a film that is made again has a new id, so it is spoken of again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::answers;
use super::films::{Film, Films, Filter, SubjectKind};
use super::tab::{self, Picture, Stamp};
use crate::day::{self, Day};

/// A film of the list, and what the disk has of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shelved {
    pub film: Film,
    /// None: its file is gone from Glasscode's folder.
    pub path: Option<PathBuf>,
    /// The copy of a pull request's film that GitHub takes.
    pub small: Option<PathBuf>,
}

/// Every film on this computer, newest first.
pub fn read(root: &Path) -> anyhow::Result<Vec<Shelved>> {
    let films = Films::at(root);
    let there = |path: PathBuf| path.is_file().then_some(path);
    Ok(films.list(&Filter::default())?.into_iter().map(|film| Shelved { path: there(films.film(&film.id)), small: there(films.small(&film.id)), film }).collect())
}

/// The picture of the film `id`, when there is one. `had` is the one the caller shows.
pub fn picture(root: &Path, id: &str, had: Option<&Stamp>) -> Option<Picture> {
    let films = Films::at(root);
    tab::read(&films.dir, tab::stamp(&films.picture(id))?, had)
}

// ----- the page ----------------------------------------------------------------------------------

/// What the person looks for on the page.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look<'a> {
    /// What is in the search field.
    pub words: &'a str,
    /// The project's id; None for all of them.
    pub project: Option<&'a str>,
}

impl Look<'_> {
    pub fn takes_project(&self, project: Option<&str>) -> bool {
        self.project.is_none_or(|wanted| project == Some(wanted))
    }

    /// Whether each of the words is somewhere in `texts`, in any order.
    pub fn takes_words(&self, texts: &[&str]) -> bool {
        let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
        self.words.to_lowercase().split_whitespace().all(|word| texts.iter().any(|text| text.contains(word)))
    }

    /// `project` and `subject` are what the card says of them: what is read there can be looked for.
    pub fn takes(&self, film: &Film, project: &str, subject: &str) -> bool {
        self.takes_project(film.project.as_deref()) && self.takes_words(&[&film.title, &film.teaches, &film.request, &film.subject.reference, project, subject])
    }
}

/// The projects that have films, each once, those with the newest film first.
pub fn projects<'a>(films: impl IntoIterator<Item = &'a Film>) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for project in films.into_iter().filter_map(|film| film.project.as_deref()) {
        if !out.contains(&project) {
            out.push(project);
        }
    }
    out
}

/// What the film is about, as a card says it. `session` is the title of the session it is about,
/// while there is one.
pub fn subject(film: &Film, session: Option<&str>) -> String {
    let about = match film.subject.kind {
        SubjectKind::Session => match session {
            Some(title) => format!("Session “{title}”"),
            None => "A closed session".into(),
        },
        SubjectKind::PullRequest => format!("Pull request {}", film.subject.reference),
        SubjectKind::Branch => format!("Branch {}", film.subject.reference),
        // The title of a film that nobody asked for in words is its topic: say what it teaches.
        SubjectKind::Topic if film.subject.reference.trim() == film.title.trim() && !film.teaches.trim().is_empty() => film.teaches.trim().into(),
        SubjectKind::Topic => film.subject.reference.trim().into(),
    };
    about.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "1:07 · shop · Yesterday".
pub fn facts(film: &Film, project: Option<&str>, today: Day) -> String {
    let made = day::local(film.created as i64);
    let ((year, ..), (this_year, ..)) = (day::to_civil(made), day::to_civil(today));
    let when = match today - made {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if year == this_year => day::short(made),
        _ => format!("{} {year}", day::short(made)),
    };
    [Some(answers::length(film.seconds)), project.map(str::to_string), Some(when)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// What can be done with a film.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Deed {
    Play,
    ShowInFolder,
    CopyPath,
    CopySmallPath,
    SaveCopy,
    OpenSession,
    Delete,
}

impl Deed {
    /// Its name on a card's menu.
    pub fn label(self) -> &'static str {
        match self {
            Deed::Play => "Play",
            Deed::ShowInFolder => "Show in folder",
            Deed::CopyPath => "Copy path",
            Deed::CopySmallPath => "Copy path of the small one",
            Deed::SaveCopy => "Save a copy…",
            Deed::OpenSession => "Open its session",
            Deed::Delete => "Delete…",
        }
    }
}

impl Shelved {
    /// What a card offers, in this order. `session`: one of its sessions is still there.
    pub fn deeds(&self, session: bool) -> Vec<Deed> {
        if self.path.is_none() {
            return vec![Deed::Delete];
        }
        let small = self.small.is_some().then_some(Deed::CopySmallPath);
        [Some(Deed::Play), Some(Deed::ShowInFolder), Some(Deed::CopyPath), small, Some(Deed::SaveCopy), session.then_some(Deed::OpenSession), Some(Deed::Delete)].into_iter().flatten().collect()
    }
}

/// The session a film's card opens: the one that made it, which can still change it, else the one
/// it was asked for from.
pub fn session_of(film: &Film, there: impl Fn(&str) -> bool) -> Option<&str> {
    [&film.film_session, &film.session].into_iter().flatten().map(String::as_str).find(|id| there(id))
}

/// The film session that has no other film than `id`: with that one goes the storyboard it was
/// made from (`start::deleted`).
pub fn only_film_of<'a>(films: &'a [Shelved], id: &str) -> Option<&'a str> {
    let maker = films.iter().find(|shelved| shelved.film.id == id)?.film.film_session.as_deref()?;
    let others = films.iter().any(|shelved| shelved.film.id != id && shelved.film.film_session.as_deref() == Some(maker));
    (!others).then_some(maker)
}

/// What a film that is being made is called until it has a title: what its film session is about,
/// else the name of its storyboard's folder.
pub fn working_title(film_session: Option<&str>, storyboard: &Path) -> String {
    let named = film_session.map(|title| title.trim().strip_prefix(NAMED.trim_end()).unwrap_or(title).trim().to_string()).filter(|title| !title.is_empty());
    named.unwrap_or_else(|| {
        let folder = storyboard.parent().and_then(Path::file_name).map(|name| name.to_string_lossy().replace(['-', '_'], " ")).unwrap_or_default();
        let mut letters = folder.trim().chars();
        letters.next().map_or("A film".into(), |first| first.to_uppercase().chain(letters).collect())
    })
}

/// How the title of a film session starts.
pub const NAMED: &str = "Show me how: ";

// ----- a film that is ready ----------------------------------------------------------------------

/// The film that the strip over `session` speaks of: the newest one it asked for or made, until the
/// person put it away.
pub fn strip<'a>(films: &'a [Shelved], session: &str, dismissed: &BTreeSet<String>) -> Option<&'a Shelved> {
    let of_it = Filter { session: Some(session.into()), ..Filter::default() };
    films.iter().find(|shelved| shelved.path.is_some() && of_it.takes(&shelved.film)).filter(|shelved| !dismissed.contains(&shelved.film.id))
}

/// The newest film about the pull request `reference` (`owner/name#42`).
pub fn of_pull_request<'a>(films: &'a [Shelved], reference: &str) -> Option<&'a Shelved> {
    films.iter().find(|shelved| shelved.path.is_some() && shelved.film.subject.kind == SubjectKind::PullRequest && shelved.film.subject.reference.eq_ignore_ascii_case(reference))
}

/// Forget the strips of films that are gone; whether there were any. `films` is the whole list as it
/// was read: one that could not be read forgets nothing.
pub fn forget_gone(dismissed: &mut BTreeSet<String>, films: &[Shelved]) -> bool {
    let before = dismissed.len();
    dismissed.retain(|id| films.iter().any(|shelved| shelved.film.id == *id));
    dismissed.len() < before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memstore::tests_support::Scratch;
    use crate::video::films::{Length, Subject};

    fn film(id: &str, title: &str, kind: SubjectKind, reference: &str) -> Film {
        Film {
            id: id.into(),
            title: title.into(),
            teaches: String::new(),
            subject: Subject { kind, reference: reference.into() },
            request: String::new(),
            project: Some("p-shop".into()),
            session: None,
            film_session: None,
            length: Length::Standard,
            seconds: 67.,
            bytes: 3_100_000,
            voice: "system".into(),
            draft: false,
            chapter: None,
            created: 1_790_000_000,
        }
    }

    fn shelved(film: Film) -> Shelved {
        Shelved { path: Some(format!("/videos/{}.mp4", film.id).into()), small: None, film }
    }

    /// Three films as they are filed, one after the other, the second without its file.
    #[test]
    fn the_list_is_read_newest_first_with_what_the_disk_has() {
        let scratch = Scratch::new();
        let root = scratch.at("home");
        assert_eq!(read(&root).unwrap(), [], "no film was ever made");
        assert!(!root.exists(), "and a look makes no folder");
        let films = Films::at(&root);
        std::fs::create_dir_all(&films.dir).unwrap();
        for (id, title) in [("a", "First"), ("b", "Second"), ("c", "Third")] {
            films.add(film(id, title, SubjectKind::Topic, title)).unwrap();
        }
        std::fs::write(films.film("a"), "film").unwrap();
        std::fs::write(films.film("c"), "film").unwrap();
        std::fs::write(films.small("c"), "film").unwrap();
        std::fs::write(films.picture("c"), "picture").unwrap();
        let list = read(&root).unwrap();
        assert_eq!(list.iter().map(|shelved| shelved.film.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        assert_eq!(list.iter().map(|shelved| (shelved.path.is_some(), shelved.small.is_some())).collect::<Vec<_>>(), [(true, true), (false, false), (true, false)]);

        let first = picture(&root, "c", None).unwrap();
        assert_eq!(first.bytes.as_deref(), Some(b"picture".as_slice()));
        assert_eq!(picture(&root, "c", Some(&first.stamp)).unwrap().bytes, None, "the caller has it already");
        assert!(picture(&root, "a", None).is_none(), "a film can be without one");
    }

    #[test]
    fn a_film_whose_file_is_gone_can_only_be_deleted() {
        let whole = Shelved { small: Some("/videos/a-small.mp4".into()), ..shelved(film("a", "A", SubjectKind::Topic, "A")) };
        assert_eq!(whole.deeds(true), [Deed::Play, Deed::ShowInFolder, Deed::CopyPath, Deed::CopySmallPath, Deed::SaveCopy, Deed::OpenSession, Deed::Delete]);
        assert_eq!(Shelved { small: None, ..whole.clone() }.deeds(false), [Deed::Play, Deed::ShowInFolder, Deed::CopyPath, Deed::SaveCopy, Deed::Delete]);
        assert_eq!(Shelved { path: None, ..whole }.deeds(true), [Deed::Delete]);
    }

    #[test]
    fn the_page_is_searched_by_what_a_card_says() {
        let mut lied = film("a", "The cache that lied", SubjectKind::Session, "s-1");
        lied.teaches = "Why an old answer came back".into();
        let takes = |words: &str, project: Option<&str>| Look { words, project }.takes(&lied, "Shop", "Session “Fix the stale prices”");
        assert!(takes("", None) && takes("  ", Some("p-shop")) && takes("CACHE", None));
        assert!(takes("lied shop", None), "words from the title and from the project's name");
        assert!(takes("stale", None) && takes("old answer", None));
        assert!(!takes("cache relay", None), "each word counts");
        assert!(!takes("", Some("p-relay")) && !takes("cache", Some("p-relay")));
        // One that belongs to no project is only among all of them.
        let topic = Film { project: None, ..lied.clone() };
        assert!(Look::default().takes(&topic, "", "") && !Look { project: Some("p-shop"), words: "" }.takes(&topic, "", ""));
    }

    #[test]
    fn the_projects_to_choose_from_are_those_with_films() {
        let of = |id: &str, project: Option<&str>| Film { project: project.map(str::to_string), ..film(id, id, SubjectKind::Topic, id) };
        let films = [of("d", Some("p-shop")), of("c", None), of("b", Some("p-relay")), of("a", Some("p-shop"))];
        assert_eq!(projects(&films), ["p-shop", "p-relay"]);
    }

    #[test]
    fn a_card_says_what_its_film_is_about_and_when_it_was_made() {
        assert_eq!(subject(&film("a", "A", SubjectKind::Session, "s-1"), Some("Fix the stale prices")), "Session “Fix the stale prices”");
        assert_eq!(subject(&film("a", "A", SubjectKind::Session, "s-1"), None), "A closed session");
        assert_eq!(subject(&film("a", "A", SubjectKind::PullRequest, "acme/app#42"), None), "Pull request acme/app#42");
        assert_eq!(subject(&film("a", "A", SubjectKind::Branch, "feat/cache"), None), "Branch feat/cache");
        assert_eq!(subject(&film("a", "A", SubjectKind::Topic, "how does the cache\nforget?"), None), "how does the cache forget?");
        let titled = Film { teaches: "Two clocks disagree.".into(), ..film("a", "A", SubjectKind::Topic, "A") };
        assert_eq!(subject(&titled, None), "Two clocks disagree.", "not its title twice");

        let lied = film("a", "A", SubjectKind::Topic, "A");
        let made = day::local(lied.created as i64);
        assert_eq!(facts(&lied, Some("shop"), made), "1:07 · shop · Today");
        assert_eq!(facts(&lied, None, made + 1), "1:07 · Yesterday");
        assert_eq!(facts(&lied, None, made + 5), format!("1:07 · {}", day::short(made)));
        assert_eq!(facts(&lied, None, made + 400), format!("1:07 · {} 2026", day::short(made)));
    }

    #[test]
    fn a_film_in_the_making_has_a_name_too() {
        let storyboard = Path::new("/wt/shop/.show-me-how/the-cache-video/storyboard.json");
        assert_eq!(working_title(Some("Show me how: #42 Keep the prices"), storyboard), "#42 Keep the prices");
        assert_eq!(working_title(Some("The person's own name"), storyboard), "The person's own name");
        assert_eq!(working_title(None, storyboard), "The cache video");
        assert_eq!((working_title(Some("Show me how: "), Path::new("storyboard.json")).as_str(), working_title(None, Path::new("")).as_str()), ("A film", "A film"));
    }

    #[test]
    fn a_card_opens_the_session_that_made_the_film_while_it_is_there() {
        let made = Film { session: Some("s-1".into()), film_session: Some("film-1".into()), ..film("a", "A", SubjectKind::Session, "s-1") };
        assert_eq!(session_of(&made, |_| true), Some("film-1"));
        assert_eq!(session_of(&made, |id| id == "s-1"), Some("s-1"));
        assert_eq!(session_of(&made, |_| false), None);
    }

    #[test]
    fn the_last_film_of_a_session_is_known() {
        let by = |id: &str, maker: Option<&str>| shelved(Film { film_session: maker.map(str::to_string), ..film(id, id, SubjectKind::Topic, id) });
        let films = [by("d", None), by("c", Some("film-2")), by("b", Some("film-1")), by("a", Some("film-1"))];
        assert_eq!(only_film_of(&films, "c"), Some("film-2"));
        assert_eq!((only_film_of(&films, "a"), only_film_of(&films, "d"), only_film_of(&films, "x")), (None, None, None));
    }

    /// The newest film of a session is spoken of once, in the session it is about and in the one that
    /// made it.
    #[test]
    fn a_strip_shows_the_newest_film_until_it_is_put_away() {
        let of = |id: &str, session: &str, maker: &str| shelved(Film { session: Some(session.into()), film_session: Some(maker.into()), ..film(id, id, SubjectKind::Session, session) });
        let mut films = vec![of("c", "s-2", "film-3"), of("b", "s-1", "film-2"), of("a", "s-1", "film-1")];
        let mut dismissed = BTreeSet::new();
        let shows = |films: &[Shelved], session: &str, dismissed: &BTreeSet<String>| strip(films, session, dismissed).map(|shelved| shelved.film.id.clone());
        assert_eq!(shows(&films, "s-1", &dismissed).as_deref(), Some("b"));
        assert_eq!(shows(&films, "film-2", &dismissed).as_deref(), Some("b"));
        assert_eq!(shows(&films, "film-1", &dismissed).as_deref(), Some("a"));
        assert_eq!(shows(&films, "s-9", &dismissed), None);

        dismissed.insert("b".into());
        assert_eq!((shows(&films, "s-1", &dismissed), shows(&films, "film-2", &dismissed)), (None, None), "and the older one does not come after it");
        assert_eq!(shows(&films, "s-2", &dismissed).as_deref(), Some("c"));

        // Made again, it has another id: that is news. What was put away of the old one goes.
        films[1] = of("b2", "s-1", "film-2");
        assert_eq!(shows(&films, "s-1", &dismissed).as_deref(), Some("b2"));
        assert!(forget_gone(&mut dismissed, &films) && dismissed.is_empty());
        dismissed.insert("c".into());
        assert!(!forget_gone(&mut dismissed, &films) && dismissed.len() == 1);

        // One whose file is gone cannot be played: the one before it can.
        films[1].path = None;
        assert_eq!(shows(&films, "s-1", &BTreeSet::new()).as_deref(), Some("a"));
    }

    #[test]
    fn a_pull_request_has_its_newest_film() {
        let mut films = vec![
            shelved(film("d", "D", SubjectKind::Topic, "acme/app#42")),
            shelved(film("c", "C", SubjectKind::PullRequest, "acme/app#420")),
            shelved(film("b", "B", SubjectKind::PullRequest, "Acme/App#42")),
            shelved(film("a", "A", SubjectKind::PullRequest, "acme/app#42")),
        ];
        let of = |films: &[Shelved], reference: &str| of_pull_request(films, reference).map(|shelved| shelved.film.id.clone());
        assert_eq!(of(&films, "acme/app#42").as_deref(), Some("b"));
        assert_eq!(of(&films, "acme/app#7"), None);
        films[2].path = None;
        assert_eq!(of(&films, "acme/app#42").as_deref(), Some("a"));
    }
}
