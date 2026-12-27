//! The storyboard a command names: which file it may be, and what Glasscode reads in it.
//!
//! The app runs the engine on it with the person's own rights, and an agent may have written it after
//! reading a stranger's text. So:
//!
//! - **It is a plain file in the scratch folder of the worktree the command came from** ([`find`]).
//!   Any other path is refused before a program starts, and one on another drive or another computer
//!   before the disk is touched: Windows signs in to a computer that a path names.
//! - **It is read once** ([`read`]), through an open that follows no link. The engine gets these bytes
//!   in a folder of the app's own ([`super::work`]) and never opens the session's file.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::{paths, sys};

/// The folder of a worktree that films are prepared in. Git does not see it.
pub const FOLDER: &str = ".show-me-how";

/// The contact sheet, beside the storyboard.
pub const SHEET: &str = "sheet.png";

/// The worktree a folder is in: the nearest one up that git knows, for a command typed in a shell
/// tab.
pub fn worktree_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|dir| dir.join(".git").exists()).map(Path::to_path_buf)
}

/// Where a command came from: it settles which worktree its storyboard must lie in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A session's own worktree, as the app has it: what the session says of its folder does not
    /// count.
    Worktree(PathBuf),
    /// The folder a command was typed in; its worktree is the one git finds from there.
    Folder(PathBuf),
}

impl Place {
    /// The worktree, and the storyboard `path` names in it ([`find`]).
    pub fn find(&self, path: &Path) -> Result<(PathBuf, PathBuf), String> {
        let worktree = match self {
            Place::Worktree(worktree) => worktree.clone(),
            Place::Folder(folder) => worktree_of(folder).ok_or_else(|| format!("{} is in no git repository: run this in the worktree the storyboard is in.", folder.display()))?,
        };
        let storyboard = find(&worktree, path)?;
        Ok((worktree, storyboard))
    }
}

/// The storyboard `path` names in the scratch folder of `worktree`, or why it is refused. A
/// relative path is the caller's to complete (`World::expand`).
pub fn find(worktree: &Path, path: &Path) -> Result<PathBuf, String> {
    let path = sys::clean_path(path);
    if path.components().any(|part| part == Component::ParentDir) {
        return Err(format!("A storyboard's path goes down only, without “..”: {} is refused.", path.display()));
    }
    // What lies below the worktree is then looked at under the worktree's own name.
    let below = paths::below(worktree, &path).or_else(|| by_another_name(worktree, &path));
    let below = below.filter(|below| below.starts_with(FOLDER) && below.components().count() > 1);
    let Some(below) = below else {
        return Err(format!("A storyboard lies in {} of this session's worktree, and {} does not.", worktree.join(FOLDER).display(), path.display()));
    };
    if below.components().any(ends_oddly) {
        return Err(format!("No name in a storyboard's path ends in a space or a dot: {} is refused.", path.display()));
    }
    let mut at = worktree.to_path_buf();
    for part in &below {
        at.push(part);
        plain(&at)?;
    }
    if !at.is_file() {
        return Err(format!("{} is not a file.", at.display()));
    }
    Ok(at)
}

/// Whether Windows can take the name for another one: it drops spaces and dots from the end of a
/// path's last name and can keep them in a name before it, so a look at the folder `art ` is one at
/// `art`, and a look at a file in it is not. No system needs such a name here.
fn ends_oddly(name: Component) -> bool {
    matches!(name, Component::Normal(name) if name.to_string_lossy().ends_with([' ', '.']))
}

/// What of `path` lies below `worktree` when it names the worktree another way: a junction, a link
/// or a short name of the person's. It is looked at from the top down, so nothing below the
/// worktree is followed here, and nothing that leads to another drive or computer is.
fn by_another_name(worktree: &Path, path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || paths::drive(path) != paths::drive(worktree) || path.components().any(ends_oddly) {
        return None;
    }
    for dir in from_the_top(path) {
        if !stays(dir, worktree, LINKS) {
            return None;
        }
        if sys::same_path(dir, worktree) {
            return path.strip_prefix(dir).ok().map(Path::to_path_buf);
        }
    }
    None
}

/// How many links may lead to each other.
const LINKS: u32 = 8;

fn from_the_top(path: &Path) -> Vec<&Path> {
    let mut dirs: Vec<&Path> = path.ancestors().collect();
    dirs.reverse();
    dirs
}

/// Whether `at` is there and, when it is a link, leads to a place on the worktree's own drive. What
/// is above it was looked at before.
fn stays(at: &Path, worktree: &Path, links: u32) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(at) else { return false };
    if !meta.file_type().is_symlink() {
        return true;
    }
    let Some(target) = std::fs::read_link(at).ok().map(|target| sys::clean_path(&at.parent().unwrap_or(at).join(target))) else { return false };
    links > 0 && paths::drive(&target) == paths::drive(worktree) && from_the_top(&target).into_iter().all(|dir| stays(dir, worktree, links - 1))
}

/// It is there, and it is itself: not a link and not a junction.
fn plain(at: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(at) {
        Ok(meta) if sys::is_link(&meta) => Err(format!("{} is a link, and a film is not made through one.", at.display())),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(format!("There is no {}.", at.display())),
        Err(error) => Err(format!("{} could not be looked at: {error}.", at.display())),
    }
}

/// The most a storyboard may hold. The longest film's is far below it.
const MOST: u64 = 2 * 1024 * 1024;
/// How much of its title and of its one sentence is kept, in letters: they are shown in a list and
/// a toast, and an agent may have written them after reading a stranger's text.
const TITLE: usize = 80;
const TEACHES: usize = 160;
/// The most pictures one storyboard may name. A film has a few; each is opened and copied while
/// every other film waits.
const PICTURES: usize = 200;

/// A storyboard as it was when it was read. It is not read again.
pub struct Storyboard {
    /// The session's file, for messages.
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    value: Value,
}

/// Read the storyboard that [`find`] found in `worktree`.
pub fn read(worktree: &Path, storyboard: &Path) -> Result<Storyboard, String> {
    let bytes = own_bytes(worktree, storyboard, MOST)?.ok_or_else(|| format!("There is no {}.", storyboard.display()))?;
    let value = serde_json::from_slice(&bytes).map_err(|error| format!("{} is not valid JSON: {error}.", storyboard.display()))?;
    Ok(Storyboard { path: storyboard.to_path_buf(), bytes, value })
}

/// The bytes of a plain file below `worktree`, when it has no more than `most`; None when there is
/// none.
pub(super) fn own_bytes(worktree: &Path, file: &Path, most: u64) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read as _;
    let below = paths::below(worktree, file).unwrap_or_default();
    let mut bytes = Vec::new();
    match sys::open_inside(worktree, &below).and_then(|opened| opened.take(most + 1).read_to_end(&mut bytes)) {
        Ok(_) if bytes.len() as u64 > most => Err(format!("{} is larger than {} MB.", file.display(), most / 1024 / 1024)),
        Ok(_) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{} could not be read: {error}.", file.display())),
    }
}

/// What Glasscode files of a storyboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    pub title: String,
    /// `remember`: the one sentence the film teaches.
    pub teaches: String,
    /// [`Storyboard::length`].
    pub length: Option<f64>,
}

impl Storyboard {
    /// Its words, on one line each, without control characters, and no longer than a list can show.
    /// The engine judges the storyboard itself (`lint`).
    pub fn words(&self) -> Result<Words, String> {
        let line = |name: &str, most: usize| {
            let text = crate::runtime::wrap::clean(self.value[name].as_str().unwrap_or_default());
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.chars().count() > most { format!("{}…", text.chars().take(most - 1).collect::<String>().trim_end()) } else { text }
        };
        let title = Some(line("title", TITLE)).filter(|title| !title.is_empty()).ok_or_else(|| format!("{} has no title.", self.path.display()))?;
        Ok(Words { title, teaches: line("remember", TEACHES), length: self.length() })
    }

    /// How many seconds it is meant to take.
    pub fn length(&self) -> Option<f64> {
        self.value["length"].as_f64()
    }

    /// The pictures it may show, relative to it: whatever a `src` in it names that the engine would
    /// take (`make.mjs`, `loadImages`). A picture is named by a prop, by a prop of a set, and by an
    /// act that changes one, so every `src` counts. One that goes up, that starts at the top of a
    /// disk or that is no picture is not among them, and the engine then says so. More than
    /// [`PICTURES`] are refused.
    pub fn pictures(&self) -> Result<Vec<PathBuf>, String> {
        fn look(value: &Value, seen: &mut HashSet<PathBuf>, found: &mut Vec<PathBuf>) {
            match value {
                Value::Object(fields) => {
                    for (name, value) in fields {
                        if let (true, Some(picture)) = (name == "src", value.as_str().and_then(picture))
                            && seen.insert(picture.clone())
                        {
                            found.push(picture);
                        }
                        look(value, seen, found);
                    }
                }
                Value::Array(values) => values.iter().for_each(|value| look(value, seen, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        look(&self.value, &mut HashSet::new(), &mut found);
        if found.len() > PICTURES {
            return Err(format!("{} names {} pictures, and a film shows at most {PICTURES}.", self.path.display(), found.len()));
        }
        Ok(found)
    }
}

/// The path of a picture in the storyboard's own folder or below it, from a `src`; both slashes part
/// names, as the engine reads them on every system. None for a name that Windows can take for another
/// one ([`ends_oddly`]).
fn picture(src: &str) -> Option<PathBuf> {
    const SLASHES: [char; 2] = ['/', '\\'];
    let kind = src.rsplit_once('.').map(|(_, kind)| kind.to_ascii_lowercase())?;
    let astray = |name: &str| name.contains(':') || name != "." && name.ends_with([' ', '.']);
    if src.starts_with(SLASHES) || src.split(SLASHES).any(astray) || !["png", "jpg", "jpeg", "webp"].contains(&kind.as_str()) {
        return None;
    }
    Some(src.split(SLASHES).filter(|name| !matches!(*name, "" | ".")).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A worktree with a storyboard in its scratch folder.
    fn worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let worktree = home.path().join("shop");
        let folder = worktree.join(FOLDER).join("session-1-video");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir(worktree.join(".git")).unwrap();
        let storyboard = folder.join("storyboard.json");
        std::fs::write(&storyboard, "{}").unwrap();
        (home, worktree, storyboard)
    }

    /// A link to a folder: a junction on Windows, which needs no rights and must work there.
    pub(crate) fn link(link: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let out = sys::command("cmd").arg("/c").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn a_storyboard_in_the_scratch_folder_is_found() {
        let (_home, worktree, storyboard) = worktree();
        assert_eq!(find(&worktree, &storyboard), Ok(storyboard.clone()));
        assert_eq!(find(&worktree, &worktree.join("src").join("..").join(FOLDER)).unwrap_err().split(':').next(), Some("A storyboard's path goes down only, without “..”"));
        // As Windows sees it: another case, and the slashes of Git Bash.
        #[cfg(windows)]
        {
            let shouted = PathBuf::from(worktree.to_string_lossy().to_uppercase().replace('\\', "/"));
            assert_eq!(find(&worktree, &shouted.join(FOLDER).join("session-1-video").join("storyboard.json")), Ok(storyboard));
        }
    }

    #[test]
    fn a_command_finds_the_storyboards_of_its_own_worktree_only() {
        let (home, worktree, storyboard) = worktree();
        let found = Ok((worktree.clone(), storyboard.clone()));
        assert_eq!(Place::Worktree(worktree.clone()).find(&storyboard), found);
        // Typed in a folder below it.
        std::fs::create_dir(worktree.join("src")).unwrap();
        assert_eq!(Place::Folder(worktree.join("src")).find(&storyboard), found);
        // Another session's worktree has it not, and a folder outside every repository has none.
        let other = home.path().join("web");
        std::fs::create_dir(&other).unwrap();
        assert!(Place::Worktree(other.clone()).find(&storyboard).unwrap_err().starts_with("A storyboard lies in "));
        assert!(Place::Folder(other).find(&storyboard).unwrap_err().ends_with("run this in the worktree the storyboard is in."));
    }

    #[test]
    fn a_path_outside_the_scratch_folder_is_refused() {
        let (home, worktree, storyboard) = worktree();
        let elsewhere = home.path().join("web").join(FOLDER).join("a-video");
        std::fs::create_dir_all(&elsewhere).unwrap();
        for file in [worktree.join("storyboard.json"), elsewhere.join("storyboard.json"), home.path().join("storyboard.json")] {
            std::fs::write(&file, "{}").unwrap();
            let why = find(&worktree, &file).unwrap_err();
            assert!(why.starts_with("A storyboard lies in ") && why.ends_with(" does not."), "{why}");
        }
        for out in [worktree.join(FOLDER), worktree.clone(), PathBuf::from("storyboard.json"), PathBuf::new()] {
            assert!(find(&worktree, &out).unwrap_err().starts_with("A storyboard lies in "), "{}", out.display());
        }
        let up = storyboard.parent().unwrap().join("..").join("..").join("storyboard.json");
        assert!(up.exists());
        assert!(find(&worktree, &up).unwrap_err().contains("without “..”"));
    }

    #[test]
    fn a_storyboard_that_is_not_there_or_not_a_file_is_refused() {
        let (_home, worktree, storyboard) = worktree();
        let folder = storyboard.parent().unwrap();
        assert_eq!(find(&worktree, &folder.join("none.json")), Err(format!("There is no {}.", folder.join("none.json").display())));
        assert_eq!(find(&worktree, folder), Err(format!("{} is not a file.", folder.display())));
    }

    #[test]
    fn no_link_on_the_way_is_followed() {
        let (home, worktree, storyboard) = worktree();
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("storyboard.json"), "{}").unwrap();
        let through = worktree.join(FOLDER).join("linked");
        link(&through, &outside);
        assert!(through.join("storyboard.json").is_file());
        assert_eq!(find(&worktree, &through.join("storyboard.json")), Err(format!("{} is a link, and a film is not made through one.", through.display())));
        // The scratch folder itself.
        let other = home.path().join("other");
        std::fs::create_dir(&other).unwrap();
        link(&other.join(FOLDER), &outside);
        assert!(find(&other, &other.join(FOLDER).join("storyboard.json")).unwrap_err().contains("is a link"));
        // The worktree may be reached by another name: that is the person's own.
        let named = home.path().join("named");
        link(&named, &worktree);
        let below = storyboard.strip_prefix(&worktree).unwrap();
        assert_eq!(find(&worktree, &named.join(below)), Ok(storyboard));
    }

    #[test]
    fn a_name_that_ends_in_a_space_or_a_dot_is_refused() {
        let (_home, worktree, storyboard) = worktree();
        let folder = worktree.join(FOLDER);
        for path in [folder.join("session-1-video ").join("storyboard.json"), folder.join("session-1-video..").join("storyboard.json"), storyboard.with_file_name("storyboard.json."), storyboard.with_file_name("storyboard.json ")] {
            assert_eq!(find(&worktree, &path), Err(format!("No name in a storyboard's path ends in a space or a dot: {} is refused.", path.display())));
        }
    }

    /// Where a path ends in such a name, Windows looks at its neighbour without the space: a junction
    /// there is not seen, and is followed all the same.
    #[cfg(windows)]
    #[test]
    fn no_junction_hides_behind_a_plain_folder() {
        let (home, worktree, storyboard) = worktree();
        let trap = |at: &Path, target: &Path| {
            let at = PathBuf::from(format!(r"\\?\{} ", at.display()));
            std::fs::create_dir(&at).unwrap();
            sys::become_a_junction(&at, target).unwrap();
            at
        };
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("storyboard.json"), "{}").unwrap();
        let in_the_folder = trap(storyboard.parent().unwrap(), &outside);
        let path = worktree.join(FOLDER).join("session-1-video ").join("storyboard.json");
        assert!(path.is_file() && plain(path.parent().unwrap()).is_ok(), "it leads outside, and does not look so");
        assert!(find(&worktree, &path).unwrap_err().starts_with("No name in "));
        // Nor is the worktree looked for behind one.
        std::fs::create_dir(home.path().join("named")).unwrap();
        let above = trap(&home.path().join("named"), home.path());
        let path = home.path().join("named ").join("shop").join(storyboard.strip_prefix(&worktree).unwrap());
        assert!(path.is_file());
        assert!(find(&worktree, &path).unwrap_err().starts_with("A storyboard lies in "));
        for trap in [in_the_folder, above] {
            std::fs::remove_dir(trap).unwrap();
        }
    }

    /// A path that names a computer makes Windows sign in to it as the person, and one that names a
    /// device opens it: no look at the disk comes before the refusal.
    #[cfg(windows)]
    #[test]
    fn a_path_on_another_computer_or_a_device_is_refused_before_it_is_opened() {
        let (_home, worktree, _) = worktree();
        let pipe = PathBuf::from(format!(r"\\.\pipe\glasscode-storyboard-{}", std::process::id()));
        let _listener = sys::control::listen(&pipe).unwrap();
        let below = Path::new(FOLDER).join("a-video").join("storyboard.json");
        for path in [pipe.clone(), pipe.join(&below), PathBuf::from(r"\\host.invalid\share").join(&below), PathBuf::from(r"\\?\UNC\host.invalid\share").join(&below)] {
            assert!(find(&worktree, &path).unwrap_err().starts_with("A storyboard lies in "), "{}", path.display());
        }
        // A pipe takes one program for each time it waits: nobody was here before.
        std::fs::OpenOptions::new().read(true).write(true).open(&pipe).expect("the pipe was opened");
    }

    /// The path was looked at a while ago, and the worktree is the session's to write.
    #[test]
    fn a_storyboard_that_became_another_file_is_not_read() {
        let (home, worktree, storyboard) = worktree();
        let secret = home.path().join("secret.json");
        std::fs::write(&secret, r#"{"title":"The person's own"}"#).unwrap();
        std::fs::remove_file(&storyboard).unwrap();
        std::fs::hard_link(&secret, &storyboard).unwrap();
        assert!(find(&worktree, &storyboard).is_ok());
        let why = |storyboard: &Path| read(&worktree, storyboard).err().unwrap();
        assert!(why(&storyboard).contains("is not a plain file of its own folder"), "{}", why(&storyboard));
        std::fs::remove_file(&storyboard).unwrap();
        assert_eq!(why(&storyboard), format!("There is no {}.", storyboard.display()));
        std::fs::write(&storyboard, vec![b' '; MOST as usize + 1]).unwrap();
        assert_eq!(why(&storyboard), format!("{} is larger than 2 MB.", storyboard.display()));
    }

    #[test]
    fn a_shell_tabs_worktree_is_the_nearest_folder_git_knows() {
        let (home, worktree, storyboard) = worktree();
        assert_eq!(worktree_of(storyboard.parent().unwrap()), Some(worktree.clone()));
        // A linked worktree has a file there.
        let linked = home.path().join("linked");
        std::fs::create_dir_all(linked.join("src")).unwrap();
        std::fs::write(linked.join(".git"), "gitdir: elsewhere").unwrap();
        assert_eq!(worktree_of(&linked.join("src")), Some(linked));
    }

    #[test]
    fn the_words_of_a_storyboard_are_read() {
        let (_home, worktree, storyboard) = worktree();
        let read = |text: &str| {
            std::fs::write(&storyboard, text).unwrap();
            read(&worktree, &storyboard)?.words()
        };
        assert_eq!(read(r#"{"title":"The cache\n that lied","remember":"a cache never knows","length":60}"#), Ok(Words { title: "The cache that lied".into(), teaches: "a cache never knows".into(), length: Some(60.0) }));
        assert_eq!(read(r#"{"title":"T","remember":7}"#), Ok(Words { title: "T".into(), ..Words::default() }));
        assert!(read(r#"{"title":" "}"#).unwrap_err().ends_with("has no title."));
        assert!(read("{").unwrap_err().contains("is not valid JSON"));
        // They are shown in a terminal and a list: no colours, no commands to it, and an end.
        assert_eq!(read(r#"{"title":"\u001b[31mRed\u001b[0m \u0007and\r\ntwo\u202e lines"}"#).unwrap().title, "Red and two lines");
        let long = read(&serde_json::json!({ "title": "ä".repeat(500), "remember": "word ".repeat(500) }).to_string()).unwrap();
        assert_eq!((long.title.chars().count(), long.teaches.chars().count()), (TITLE, TEACHES));
        assert!(long.title.ends_with("ä…") && long.teaches.ends_with('…'));
    }

    #[test]
    fn the_pictures_of_a_storyboard_are_those_beside_it() {
        let named = |src: &str| {
            let value = serde_json::json!({ "scenes": [{ "props": { "p": { "is": "image", "src": src } } }] });
            Storyboard { path: PathBuf::new(), bytes: Vec::new(), value }.pictures().unwrap()
        };
        for (src, picture) in [("a.png", "a.png"), ("./art/b.JPG", "art/b.JPG"), ("art\\c.webp", "art/c.webp"), ("d..e.jpeg", "d..e.jpeg")] {
            assert_eq!(named(src), [picture.split('/').collect::<PathBuf>()], "{src}");
        }
        for src in ["../a.png", "art/../../a.png", "/etc/a.png", "\\a.png", "C:\\a.png", "C:a.png", "\\\\host\\share\\a.png", "a.png:b.png", "art /a.png", "art./a.png", "art\\. ./a.png", "... /a.png", "a.svg", "notes.txt", "png", ""] {
            assert_eq!(named(src), Vec::<PathBuf>::new(), "{src}");
        }
    }
    /// They are looked for while every other film waits.
    #[test]
    fn a_storyboard_names_a_bounded_number_of_pictures() {
        let named = |srcs: Vec<String>| {
            let props: Vec<Value> = srcs.into_iter().map(|src| serde_json::json!({ "is": "image", "src": src })).collect();
            Storyboard { path: PathBuf::from("storyboard.json"), bytes: Vec::new(), value: serde_json::json!({ "scenes": [{ "props": props }] }) }.pictures()
        };
        let each = |count: usize| (0..count).map(|n| format!("{n}.png")).collect::<Vec<_>>();
        let found = named([each(PICTURES), each(PICTURES)].concat()).unwrap();
        assert_eq!((found.len(), &found[0], &found[PICTURES - 1]), (PICTURES, &PathBuf::from("0.png"), &PathBuf::from("199.png")));
        assert_eq!(named(each(PICTURES + 1)), Err("storyboard.json names 201 pictures, and a film shows at most 200.".into()));
        // Each was once compared with all before it, and this took minutes.
        let started = std::time::Instant::now();
        assert!(named(each(30_000)).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }
}
