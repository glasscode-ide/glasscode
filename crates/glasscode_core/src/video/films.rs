//! The films on this computer: `videos/<id>.mp4` with its picture beside it, and one line for each
//! in `videos/index.json`.
//!
//! - **Only the app writes here.** A session asks for a film by an op and never sees this folder.
//! - **The list is read, changed and written under one lock**, and its file is replaced whole
//!   through a `.part` file, so a film that is filed while another is deleted loses neither.
//! - **A damaged list is set aside, and a new one starts empty.** The films themselves stay where
//!   they are: nothing here removes a file that no line names.
//! - **A film that is made again gets a new id.** Its new file then never has to replace one that a
//!   player holds open, which Windows refuses.
//! - **A file that no film has is named in the list too**, before it is written or while a program
//!   holds it (`leftovers`), so that a Glasscode that was closed in between removes it later.
//!
//! Every function reads or writes the disk: call them from a background task.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sys::FileLock;

/// The schema of `index.json`.
const VERSION: u32 = 1;
/// How long a file that is still held is tried again: a virus scanner or a program that is just
/// ending lets go of it in a moment.
const HELD: Duration = Duration::from_secs(2);

/// What a film is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Session,
    PullRequest,
    Topic,
    Branch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub kind: SubjectKind,
    /// The session's id, `owner/name#42`, the topic in the person's words, or the branch.
    pub reference: String,
}

/// How long a film is meant to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Length {
    /// As long as the explanation needs: the agent sets it once it has planned the lesson.
    #[default]
    Auto,
    Quick,
    Standard,
    Long,
    Walkthrough,
}

/// The most seconds one film has: the engine takes no storyboard with a higher `length`.
pub const MOST: u32 = 300;

impl Length {
    pub const ALL: [Length; 5] = [Length::Auto, Length::Quick, Length::Standard, Length::Long, Length::Walkthrough];

    /// Its word on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Length::Auto => "auto",
            Length::Quick => "quick",
            Length::Standard => "standard",
            Length::Long => "long",
            Length::Walkthrough => "walkthrough",
        }
    }

    /// Its name on a button.
    pub fn label(self) -> &'static str {
        match self {
            Length::Auto => "As long as it needs",
            Length::Quick => "Quick",
            Length::Standard => "Standard",
            Length::Long => "Long",
            Length::Walkthrough => "Walkthrough",
        }
    }

    pub fn parse(word: &str) -> Option<Length> {
        Length::ALL.into_iter().find(|length| length.key().eq_ignore_ascii_case(word.trim()))
    }

    /// What the storyboard's `length` says for it, in seconds; None when the agent decides.
    pub fn seconds(self) -> Option<u32> {
        match self {
            Length::Auto => None,
            Length::Quick => Some(30),
            Length::Standard => Some(60),
            Length::Long => Some(120),
            Length::Walkthrough => Some(MOST),
        }
    }

    /// Whether nobody set one. A file leaves it out then: an earlier Glasscode does not know the word,
    /// and would take the whole file for a damaged one.
    pub fn is_auto(&self) -> bool {
        *self == Length::Auto
    }

    /// The set one that is nearest to a film of so many seconds.
    pub fn of(seconds: f64) -> Length {
        match seconds {
            s if s <= 45.0 => Length::Quick,
            s if s <= 90.0 => Length::Standard,
            s if s <= 180.0 => Length::Long,
            _ => Length::Walkthrough,
        }
    }
}

/// The most chapters a story has.
pub const CHAPTERS: u32 = 4;

/// Which chapter of how many: what a film session says of a storyboard with `--chapter 2/3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// From 1.
    pub number: u32,
    pub of: u32,
}

impl Part {
    /// `2/3`.
    pub fn parse(word: &str) -> Result<Part, String> {
        let number = |text: &str| text.trim().parse::<u32>().ok();
        word.split_once('/')
            .and_then(|(at, of)| Some(Part { number: number(at)?, of: number(of)? }))
            .filter(|part| (2..=CHAPTERS).contains(&part.of) && (1..=part.of).contains(&part.number))
            .ok_or_else(|| format!("--chapter says which chapter of how many, such as 2/3, and a story has 2 to {CHAPTERS} (not {word})."))
    }

    /// As `--chapter` takes it.
    pub fn key(self) -> String {
        format!("{}/{}", self.number, self.of)
    }

    pub fn words(self) -> String {
        format!("chapter {} of {}", self.number, self.of)
    }
}

/// A film that is one part of a longer story.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// The same for all parts of the story ([`story`]).
    pub group: String,
    /// From 1.
    pub number: u32,
    /// How many the story has.
    #[serde(default)]
    pub of: u32,
}

impl Chapter {
    pub fn part(&self) -> Part {
        Part { number: self.number, of: self.of }
    }

    /// The story ends with it.
    pub fn is_last(&self) -> bool {
        self.of > 0 && self.number >= self.of
    }
}

/// What the chapters of one story have in common: they are about the same thing, for the same
/// request. The session that makes them is not in it, so a story that another session tells again
/// is still the same one.
pub fn story(subject: &Subject, request: &str, project: Option<&str>) -> String {
    crate::effects::short_hash(&serde_json::json!([subject, request, project]).to_string())
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Film {
    pub id: String,
    pub title: String,
    /// The one sentence a viewer should repeat.
    #[serde(default)]
    pub teaches: String,
    pub subject: Subject,
    /// What was asked for, in the person's words; empty when nobody said more than the subject.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request: String,
    /// The project's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The session it is about, or was asked for from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The session that made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_session: Option<String>,
    pub length: Length,
    pub seconds: f64,
    pub bytes: u64,
    /// Who read it: `system`, `silent` or `gemini-api`.
    #[serde(default)]
    pub voice: String,
    /// Half the size, to look at.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<Chapter>,
    /// Seconds since 1970.
    pub created: u64,
}

impl Film {
    /// Whether this is `other` made again, so that it takes its place: about the same thing, for the
    /// same request. A topic is words, so it is the same one only in the same project, and one
    /// nobody asked for in words of their own only from the same session: another agent may choose
    /// the same title. A draft never takes the place of a whole film.
    ///
    /// A chapter takes the place of the same chapter. What an earlier telling had besides, more
    /// chapters or one film of it all, goes with the last chapter and not before: until then the new
    /// story may still stay unfinished. One film of it all takes the place of the chapters.
    fn again(&self, other: &Film) -> bool {
        let part = match (&self.chapter, &other.chapter) {
            (None, None) => true,
            (None, Some(old)) => old.group == story(&self.subject, &self.request, self.project.as_deref()),
            (Some(new), None) => new.is_last(),
            (Some(new), Some(old)) => new.number == old.number || (new.is_last() && old.number > new.of),
        };
        let same = self.subject == other.subject && self.request == other.request && self.project == other.project && part;
        let by_title_alone = self.subject.kind == SubjectKind::Topic && self.request.is_empty();
        same && (!by_title_alone || self.session == other.session) && (!self.draft || other.draft)
    }
}

/// Which films a list shows; the default is all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub project: Option<String>,
    /// Films about this session, asked for from it, or made by it.
    pub session: Option<String>,
    /// Films about the pull request of this number.
    pub pr: Option<u64>,
}

impl Filter {
    pub fn takes(&self, film: &Film) -> bool {
        let project = self.project.is_none() || self.project == film.project;
        let session = self.session.is_none() || self.session == film.session || self.session == film.film_session;
        let pr = self.pr.is_none_or(|number| film.subject.kind == SubjectKind::PullRequest && film.subject.reference.rsplit_once('#').is_some_and(|(_, n)| n == number.to_string()));
        project && session && pr
    }
}

/// `index.json`.
#[derive(Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    /// Oldest first.
    films: Vec<Film>,
    /// The ids whose files are removed later: of a film that is still being made, and of one that
    /// was replaced or deleted while a program had a file of it open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    leftovers: Vec<String>,
}

impl Default for Index {
    fn default() -> Index {
        Index { version: VERSION, films: Vec::new(), leftovers: Vec::new() }
    }
}

/// The folder of the films.
#[derive(Clone, Debug)]
pub struct Films {
    pub dir: PathBuf,
}

impl Films {
    /// Under the Glasscode folder `root`.
    pub fn at(root: &Path) -> Films {
        Films { dir: root.join("videos") }
    }

    pub fn film(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.mp4"))
    }

    /// One picture of it. It is drawn after the film and may be missing.
    pub fn picture(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.png"))
    }

    /// The small copy of a pull request's film, when there is one.
    pub fn small(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}-small.mp4"))
    }

    /// Its subtitles, when they are not in the picture.
    pub fn subtitles(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.srt"))
    }

    /// The films that `filter` takes, newest first.
    pub fn list(&self, filter: &Filter) -> anyhow::Result<Vec<Film>> {
        // Nothing was ever filed: a look at the list makes no folder.
        if !self.index().exists() {
            return Ok(Vec::new());
        }
        let _lock = self.lock()?;
        Ok(self.read()?.films.into_iter().rev().filter(|film| filter.takes(film)).collect())
    }

    /// A film by its id, or by the start of it when only one starts so, among those `shown`: who asks
    /// hears nothing of another.
    pub fn find(&self, word: &str, shown: impl Fn(&Film) -> bool) -> anyhow::Result<Film> {
        let word = word.trim().to_lowercase();
        let films: Vec<Film> = self.list(&Filter::default())?.into_iter().filter(shown).collect();
        if let Some(film) = films.iter().find(|film| film.id == word) {
            return Ok(film.clone());
        }
        let fits: Vec<&Film> = films.iter().filter(|film| !word.is_empty() && film.id.starts_with(&word)).collect();
        match fits[..] {
            [film] => Ok(film.clone()),
            [] => bail!("No film {word}: `glasscode video list` shows the films and their ids."),
            _ => bail!("{} films start with {word}: {}. Give more of the id.", fits.len(), fits.iter().map(|film| film.id.as_str()).collect::<Vec<_>>().join(", ")),
        }
    }

    /// Name a film that is about to be made. Until [`Films::add`] files it, what has its name is a
    /// leftover: if Glasscode is closed meanwhile, the next render removes it.
    pub(super) fn expect(&self, id: &str) -> anyhow::Result<()> {
        let _lock = self.lock()?;
        let mut index = self.read()?;
        index.leftovers.push(id.to_string());
        self.write(&index)
    }

    /// File a film whose files are in place. The earlier films it replaces go with their files.
    pub fn add(&self, film: Film) -> anyhow::Result<Vec<Film>> {
        let _lock = self.lock()?;
        let mut index = self.read()?;
        let (replaced, kept): (Vec<Film>, Vec<Film>) = std::mem::take(&mut index.films).into_iter().partition(|other| film.again(other));
        index.films = kept;
        index.leftovers.retain(|id| *id != film.id);
        index.films.push(film);
        // Named before they are removed: a stop in between leaves files that are still known.
        index.leftovers.extend(replaced.iter().map(|film| film.id.clone()));
        self.write(&index)?;
        // The film is filed: what is left over is only looked at again next time.
        self.clear_leftovers(&mut index, |_| true, Duration::ZERO);
        Ok(replaced)
    }

    /// Whether the film `id` can be removed now: on Windows a player that has it open keeps it. It is
    /// asked before what the film was made from goes, because a film that stays is changed from that.
    pub fn can_go(&self, id: &str) -> anyhow::Result<()> {
        let _lock = self.lock()?;
        let index = self.read()?;
        let film = index.films.iter().find(|film| film.id == id).with_context(|| no_film(id))?;
        // A file that can be renamed can be removed. A stop in between leaves it under a name that
        // `sweep` removes.
        let (file, aside) = (self.film(id), self.dir.join(format!("{id}.mp4.part")));
        let until = Instant::now() + HELD;
        loop {
            let moved = std::fs::symlink_metadata(&file).and_then(|meta| if meta.is_file() { std::fs::rename(&file, &aside) } else { Err(std::io::ErrorKind::IsADirectory.into()) });
            match moved {
                Ok(()) => return super::engine::rename(&aside, &file).with_context(|| format!("“{}” could not be put back as {}", film.title, file.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) if Instant::now() >= until => return Err(error).with_context(|| held(film)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    /// Remove a film, its files and its line. One whose film a program holds open stays as it is; a
    /// picture that is held goes later.
    pub fn delete(&self, id: &str) -> anyhow::Result<Film> {
        let _lock = self.lock()?;
        let mut index = self.read()?;
        let at = index.films.iter().position(|film| film.id == id).with_context(|| no_film(id))?;
        remove(&self.film(id), HELD).with_context(|| held(&index.films[at]))?;
        // Its line goes with it, whatever holds the files beside it.
        let film = index.films.remove(at);
        index.leftovers.push(film.id.clone());
        self.write(&index)?;
        self.clear_leftovers(&mut index, |left| left == id, HELD);
        Ok(film)
    }

    /// Remove the files of the leftovers that `which` takes, with the lock held. What is still open
    /// stays named.
    fn clear_leftovers(&self, index: &mut Index, which: impl Fn(&str) -> bool, wait: Duration) {
        let before = index.leftovers.len();
        index.leftovers.retain(|id| !which(id) || self.remove_files(id, wait).is_err());
        if index.leftovers.len() < before
            && let Err(error) = self.write(index)
        {
            log::warn!("films: {error:#}");
        }
    }

    /// Remove what a render that never ended left here (Glasscode was closed, or the computer
    /// was), and what was held when its film went. Only for the one render that runs, before and
    /// after its film: another's files look the same.
    pub(super) fn sweep(&self, wait: Duration) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if [".mp4.part", ".mp4.srt", ".part.png"].iter().any(|end| name.ends_with(end))
                && let Err(error) = remove(&entry.path(), wait)
            {
                log::warn!("films: {} could not be removed: {error}", entry.path().display());
            }
        }
        if self.index().exists() {
            match self.lock().and_then(|lock| Ok((lock, self.read()?))) {
                Ok((_lock, mut index)) => self.clear_leftovers(&mut index, |_| true, Duration::ZERO),
                Err(error) => log::warn!("films: {error:#}"),
            }
        }
    }

    /// Remove the files of a film that was not filed.
    pub(super) fn undo(&self, id: &str) {
        match self.lock().and_then(|lock| Ok((lock, self.read()?))) {
            Ok((_lock, mut index)) => self.clear_leftovers(&mut index, |left| left == id, HELD),
            Err(error) => log::warn!("films: the files of {id}, which was not made, are still there: {error:#}"),
        }
    }

    /// The film first: while it cannot be removed, nothing else of it is.
    fn remove_files(&self, id: &str, wait: Duration) -> std::io::Result<()> {
        remove(&self.film(id), wait)?;
        for file in [self.small(id), self.picture(id), self.subtitles(id)] {
            remove(&file, wait)?;
        }
        Ok(())
    }

    fn index(&self) -> PathBuf {
        self.dir.join("index.json")
    }

    fn lock(&self) -> anyhow::Result<FileLock> {
        FileLock::take(&self.dir.join("index.lock"))
    }

    /// The list, with the lock held. A damaged one is moved aside; one that cannot be read, or that
    /// a newer Glasscode wrote, is an error and stays.
    fn read(&self) -> anyhow::Result<Index> {
        let path = self.index();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Index::default()),
            Err(error) => return Err(error).with_context(|| format!("could not read the list of films, {}", path.display())),
        };
        let read = serde_json::from_slice::<Value>(&bytes).and_then(|value| {
            let newer = value["version"].as_u64().is_some_and(|version| version > u64::from(VERSION));
            if newer { Ok(None) } else { serde_json::from_value::<Index>(value).map(Some) }
        });
        match read {
            Ok(Some(index)) => Ok(index),
            Ok(None) => bail!("a newer Glasscode wrote the list of films, so this one leaves it alone ({})", path.display()),
            Err(error) => {
                let aside = self.dir.join(format!("index.damaged-{}.json", crate::clock::now_ms()));
                std::fs::rename(&path, &aside).with_context(|| format!("the list of films is damaged and could not be set aside, {}", path.display()))?;
                log::error!("the list of films is damaged ({error}): it is kept as {}, and a new one starts empty", aside.display());
                Ok(Index::default())
            }
        }
    }

    fn write(&self, index: &Index) -> anyhow::Result<()> {
        let (path, part) = (self.index(), self.dir.join("index.json.part"));
        let write = || -> std::io::Result<()> {
            let mut file = std::fs::File::create(&part)?;
            std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(index)?)?;
            file.sync_all()?;
            drop(file);
            super::engine::rename(&part, &path)
        };
        write().with_context(|| format!("could not write the list of films, {}", path.display()))
    }
}

fn no_film(id: &str) -> String {
    format!("No film {id}: `glasscode video list` shows the films and their ids.")
}

fn held(film: &Film) -> String {
    format!("“{}” could not be removed; close it where it is open, then delete it again", film.title)
}

/// Remove a file, trying again for so long while something holds it. One that is not there is gone.
pub(super) fn remove(path: &Path, wait: Duration) -> std::io::Result<()> {
    let until = Instant::now() + wait;
    loop {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if Instant::now() >= until => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// How long a stopped program may hold its files (`remove`).
pub(super) const LET_GO: Duration = HELD;

#[cfg(test)]
mod tests {
    use super::*;

    pub fn film(id: &str, subject: SubjectKind, reference: &str) -> Film {
        Film {
            id: id.into(),
            title: format!("The film {id}"),
            teaches: "a cache never knows it's wrong".into(),
            subject: Subject { kind: subject, reference: reference.into() },
            request: String::new(),
            project: Some("shop".into()),
            session: None,
            film_session: None,
            length: Length::Standard,
            seconds: 65.04,
            bytes: 4_185_118,
            voice: "system".into(),
            draft: false,
            chapter: None,
            created: 1_790_000_000,
        }
    }

    /// Its files, as a render leaves them.
    fn made(films: &Films, id: &str) {
        std::fs::create_dir_all(&films.dir).unwrap();
        for file in [films.film(id), films.picture(id), films.small(id), films.subtitles(id)] {
            std::fs::write(file, id).unwrap();
        }
    }

    fn ids(films: &Films, filter: &Filter) -> Vec<String> {
        films.list(filter).unwrap().into_iter().map(|film| film.id).collect()
    }

    fn names(films: &Films) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&films.dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_look_at_no_films_makes_no_folder() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        assert_eq!(films.list(&Filter::default()).unwrap(), []);
        assert!(!films.dir.exists());
    }

    #[test]
    fn films_are_listed_newest_first_and_survive_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        for (id, reference) in [("aa1", "one"), ("aa2", "two"), ("bb3", "three")] {
            assert_eq!(films.add(film(id, SubjectKind::Topic, reference)).unwrap(), []);
        }
        assert_eq!(ids(&Films::at(root.path()), &Filter::default()), ["bb3", "aa2", "aa1"]);
        assert_eq!(Films::at(root.path()).find("aa2", |_| true).unwrap(), film("aa2", SubjectKind::Topic, "two"));
        assert_eq!(names(&films), ["index.json", "index.lock"], "no part file stays");
    }

    #[test]
    fn a_film_is_found_by_the_start_of_its_id_when_only_one_starts_so() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        for (id, reference) in [("aa1", "one"), ("aa2", "two"), ("bb3", "three")] {
            films.add(film(id, SubjectKind::Topic, reference)).unwrap();
        }
        let find = |word: &str| films.find(word, |_| true);
        assert_eq!(find(" BB ").unwrap().id, "bb3");
        // Who may not be told of one hears nothing of it, and it makes no other harder to name.
        assert_eq!(films.find("aa", |film| film.id != "aa1").unwrap().id, "aa2");
        assert!(films.find("aa1", |film| film.id != "aa1").unwrap_err().to_string().starts_with("No film aa1:"));
        assert_eq!(find("aa").unwrap_err().to_string(), "2 films start with aa: aa2, aa1. Give more of the id.");
        for none in ["cc", ""] {
            assert!(find(none).unwrap_err().to_string().starts_with(&format!("No film {none}:")), "{none}");
        }
    }

    #[test]
    fn a_list_can_be_of_a_project_a_session_or_a_pull_request() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        films.add(Film { session: Some("s1".into()), film_session: Some("f1".into()), ..film("a", SubjectKind::Session, "s1") }).unwrap();
        films.add(film("b", SubjectKind::PullRequest, "acme/shop#42")).unwrap();
        films.add(Film { project: Some("web".into()), ..film("c", SubjectKind::PullRequest, "acme/web#142") }).unwrap();
        films.add(film("d", SubjectKind::Topic, "issue #42")).unwrap();
        let of = |filter: Filter| ids(&films, &filter);
        assert_eq!(of(Filter { project: Some("shop".into()), ..Filter::default() }), ["d", "b", "a"]);
        assert_eq!(of(Filter { session: Some("s1".into()), ..Filter::default() }), ["a"]);
        assert_eq!(of(Filter { session: Some("f1".into()), ..Filter::default() }), ["a"]);
        assert_eq!(of(Filter { pr: Some(42), ..Filter::default() }), ["b"]);
        assert_eq!(of(Filter { pr: Some(42), project: Some("web".into()), ..Filter::default() }), Vec::<String>::new());
    }

    #[test]
    fn a_film_made_again_replaces_the_earlier_one_and_another_request_does_not() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let first = film("one", SubjectKind::Session, "s1");
        made(&films, "one");
        films.add(first.clone()).unwrap();
        // The same subject, asked for in other words.
        made(&films, "two");
        let other = Film { id: "two".into(), request: "only the tests".into(), ..first.clone() };
        assert_eq!(films.add(other).unwrap(), []);
        // The same words in another project, and another part of the same story.
        assert_eq!(films.add(Film { id: "three".into(), project: Some("web".into()), ..first.clone() }).unwrap(), []);
        assert_eq!(films.add(Film { id: "four".into(), chapter: Some(Chapter { group: "g".into(), number: 2, of: 3 }), ..first.clone() }).unwrap(), []);
        // The same again.
        made(&films, "five");
        assert_eq!(films.add(Film { id: "five".into(), ..first.clone() }).unwrap(), [first]);
        assert_eq!(ids(&films, &Filter::default()), ["five", "four", "three", "two"]);
        assert!(!names(&films).iter().any(|name| name.starts_with("one")), "{:?}", names(&films));
        assert!(films.film("five").exists() && films.film("two").exists());
    }

    /// A story told again takes the place of the one before, chapter by chapter, and what it has no
    /// chapter for any more goes at its end.
    #[test]
    fn a_story_told_again_replaces_its_chapters_and_leaves_none_over() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let whole = film("whole", SubjectKind::Session, "s1");
        let group = story(&whole.subject, &whole.request, whole.project.as_deref());
        let chapter = |id: &str, number: u32, of: u32| Film { id: id.into(), chapter: Some(Chapter { group: group.clone(), number, of }), ..whole.clone() };
        let gone = |film: Film| films.add(film).unwrap().into_iter().map(|film| film.id).collect::<Vec<_>>();
        films.add(whole.clone()).unwrap();
        assert_eq!(gone(chapter("a1", 1, 3)), Vec::<String>::new(), "the one film stays until the chapters are all there");
        assert_eq!(gone(chapter("a2", 2, 3)), Vec::<String>::new());
        assert_eq!(gone(chapter("a3", 3, 3)), ["whole"]);
        // One chapter is changed.
        assert_eq!(gone(chapter("b2", 2, 3)), ["a2"]);
        // Told again in two.
        assert_eq!(gone(chapter("c1", 1, 2)), ["a1"]);
        assert_eq!(gone(chapter("c2", 2, 2)), ["a3", "b2"]);
        assert_eq!(ids(&films, &Filter::default()), ["c2", "c1"]);
        // And as one film after all. A story of something else is not touched.
        films.add(Film { request: "only the tests".into(), chapter: Some(Chapter { group: story(&whole.subject, "only the tests", Some("shop")), number: 1, of: 2 }), ..film("other", SubjectKind::Session, "s1") }).unwrap();
        assert_eq!(gone(Film { id: "one".into(), ..whole.clone() }), ["c1", "c2"]);
        assert_eq!(ids(&films, &Filter::default()), ["one", "other"]);
    }

    #[test]
    fn a_chapter_is_said_as_one_of_how_many() {
        let part = Part { number: 2, of: 3 };
        assert_eq!((Part::parse(" 2/3 "), part.key().as_str(), part.words().as_str()), (Ok(part), "2/3", "chapter 2 of 3"));
        for wrong in ["2", "0/3", "4/3", "1/1", "1/5", "a/b", ""] {
            assert_eq!(Part::parse(wrong), Err(format!("--chapter says which chapter of how many, such as 2/3, and a story has 2 to 4 (not {wrong}).")));
        }
    }

    /// A list from before a chapter said how many there are.
    #[test]
    fn an_older_chapter_still_loads() {
        let line = serde_json::json!({ "id": "a", "title": "A", "subject": { "kind": "topic", "reference": "t" }, "length": "standard", "seconds": 1.0, "bytes": 2, "chapter": { "group": "g", "number": 2 }, "created": 3 });
        let chapter = serde_json::from_value::<Film>(line).unwrap().chapter.unwrap();
        assert!(chapter.of == 0 && !chapter.is_last());
    }

    /// Two agents may well choose the same title. One's film is not the other's made again.
    #[test]
    fn a_film_of_another_session_with_the_same_title_stays() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let of = |id: &str, session: Option<&str>| Film { session: session.map(str::to_string), ..film(id, SubjectKind::Topic, "The cache that lied") };
        for (id, session) in [("one", Some("s1")), ("two", Some("s2")), ("three", None)] {
            assert_eq!(films.add(of(id, session)).unwrap(), [], "{id}");
        }
        assert_eq!(films.add(of("four", Some("s1"))).unwrap(), [of("one", Some("s1"))]);
        // The person's own words name the same film, whichever session makes it.
        let asked = |id: &str, session: &str| Film { request: "how the cache works".into(), ..of(id, Some(session)) };
        films.add(asked("five", "s1")).unwrap();
        assert_eq!(films.add(asked("six", "s2")).unwrap(), [asked("five", "s1")]);
        assert_eq!(ids(&films, &Filter::default()), ["six", "four", "three", "two"]);
    }

    #[test]
    fn a_draft_never_takes_the_place_of_a_whole_film() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let of = |id: &str, draft: bool| Film { draft, ..film(id, SubjectKind::Session, "s1") };
        films.add(of("whole", false)).unwrap();
        assert_eq!(films.add(of("draft", true)).unwrap(), []);
        assert_eq!(films.add(of("draft-2", true)).unwrap(), [of("draft", true)]);
        assert_eq!(ids(&Films::at(root.path()), &Filter::default()), ["draft-2", "whole"]);
        // The whole one takes the place of both.
        assert_eq!(films.add(of("whole-2", false)).unwrap(), [of("whole", false), of("draft-2", true)]);
        assert_eq!(ids(&films, &Filter::default()), ["whole-2"]);
        assert!(!std::fs::read_to_string(films.index()).unwrap().contains("draft"));
    }

    #[test]
    fn a_replaced_film_that_is_open_is_removed_later() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        films.add(film("one", SubjectKind::Session, "s1")).unwrap();
        // A folder in its place cannot be removed as a file, on any system: as one that is held.
        std::fs::create_dir(films.film("one")).unwrap();
        std::fs::write(films.picture("one"), "a picture").unwrap();
        films.add(film("two", SubjectKind::Session, "s1")).unwrap();
        assert_eq!(ids(&films, &Filter::default()), ["two"]);
        assert!(films.picture("one").exists());
        std::fs::remove_dir(films.film("one")).unwrap();
        films.add(film("three", SubjectKind::Topic, "else")).unwrap();
        assert!(!films.picture("one").exists());
        assert!(!std::fs::read_to_string(films.index()).unwrap().contains("leftovers"));
    }

    #[test]
    fn a_deleted_film_takes_its_files_and_one_that_is_held_stays_whole() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        for id in ["one", "two"] {
            made(&films, id);
            films.add(film(id, SubjectKind::Topic, id)).unwrap();
        }
        films.can_go("one").unwrap();
        assert!(films.film("one").is_file(), "it is only asked");
        assert_eq!(films.delete("one").unwrap().id, "one");
        assert_eq!(names(&films), ["index.json", "index.lock", "two-small.mp4", "two.mp4", "two.png", "two.srt"]);
        assert!(films.delete("one").unwrap_err().to_string().starts_with("No film one:"));
        std::fs::remove_file(films.film("two")).unwrap();
        std::fs::create_dir(films.film("two")).unwrap();
        assert_eq!(films.can_go("two").unwrap_err().to_string(), "“The film two” could not be removed; close it where it is open, then delete it again");
        assert_eq!(films.delete("two").unwrap_err().to_string(), "“The film two” could not be removed; close it where it is open, then delete it again");
        assert!(films.picture("two").exists());
        assert_eq!(ids(&films, &Filter::default()), ["two"]);
        // The film goes, and its picture is held: its line goes too, and the picture later.
        std::fs::remove_dir(films.film("two")).unwrap();
        for file in [films.small("two"), films.picture("two")] {
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
        }
        assert_eq!(films.delete("two").unwrap().id, "two");
        assert_eq!(ids(&films, &Filter::default()), Vec::<String>::new());
        for file in [films.small("two"), films.picture("two")] {
            std::fs::remove_dir(&file).unwrap();
            std::fs::write(&file, "x").unwrap();
        }
        films.sweep(Duration::ZERO);
        assert_eq!(names(&films), ["index.json", "index.lock"]);
    }

    #[test]
    fn a_damaged_list_is_set_aside_and_a_new_one_starts_empty() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        made(&films, "one");
        films.add(film("one", SubjectKind::Topic, "one")).unwrap();
        for damage in ["{\"version\":1,\"films\":[{\"id\":", "[]", ""] {
            std::fs::write(films.index(), damage).unwrap();
            assert_eq!(films.list(&Filter::default()).unwrap(), [], "{damage}");
            assert!(!films.index().exists());
            let aside = names(&films).into_iter().find(|name| name.starts_with("index.damaged-")).unwrap();
            assert_eq!(std::fs::read_to_string(films.dir.join(&aside)).unwrap(), damage);
            std::fs::remove_file(films.dir.join(aside)).unwrap();
        }
        assert!(films.film("one").exists(), "the films stay");
        films.add(film("two", SubjectKind::Topic, "two")).unwrap();
        assert_eq!(ids(&films, &Filter::default()), ["two"]);
    }

    #[test]
    fn a_list_of_a_newer_glasscode_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        std::fs::create_dir_all(&films.dir).unwrap();
        let newer = r#"{"version":2,"reels":[]}"#;
        std::fs::write(films.index(), newer).unwrap();
        assert!(films.list(&Filter::default()).unwrap_err().to_string().contains("newer Glasscode"));
        assert!(films.add(film("one", SubjectKind::Topic, "one")).is_err());
        assert_eq!(std::fs::read_to_string(films.index()).unwrap(), newer);
    }

    #[test]
    fn a_length_is_a_word_and_a_number_of_seconds() {
        for length in Length::ALL {
            assert_eq!(Length::parse(length.key()), Some(length));
            assert_eq!(length.seconds().map(|seconds| Length::of(seconds.into())), Some(length).filter(|length| !length.is_auto()));
        }
        assert_eq!((Length::parse(" Long "), Length::parse("AUTO"), Length::parse("short")), (Some(Length::Long), Some(Length::Auto), None));
        assert_eq!((Length::default(), Length::Auto.seconds()), (Length::Auto, None), "the explanation decides unless someone says otherwise");
    }
}
