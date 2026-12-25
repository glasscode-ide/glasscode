//! The storyboard a command names: which file it may be, and what Glasscode reads in it.
//!
//! The app runs the engine on this file with the person's own rights, and an agent may have written
//! it after reading a stranger's text. So it must be a plain file in the scratch folder of the
//! worktree the command came from. Any other path is refused before a program starts.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::sys;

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
    // By the folder and not by its text: a worktree can have two names (a junction, a short name,
    // another case). What lies below it is then looked at under the worktree's own name.
    let below = path.ancestors().find(|dir| sys::same_path(dir, worktree)).and_then(|dir| path.strip_prefix(dir).ok());
    let below = below.filter(|below| below.starts_with(FOLDER) && below.components().count() > 1);
    let Some(below) = below else {
        return Err(format!("A storyboard lies in {} of this session's worktree, and {} does not.", worktree.join(FOLDER).display(), path.display()));
    };
    let mut at = worktree.to_path_buf();
    for part in below {
        at.push(part);
        plain(&at)?;
    }
    if !at.is_file() {
        return Err(format!("{} is not a file.", at.display()));
    }
    Ok(at)
}

/// The scratch folder of a storyboard that [`find`] found, once nothing the engine writes there
/// would land somewhere else.
pub fn scratch(storyboard: &Path) -> Result<PathBuf, String> {
    let folder = storyboard.parent().unwrap_or(storyboard);
    for name in [SHEET, "voice"] {
        let at = folder.join(name);
        if std::fs::symlink_metadata(&at).is_ok() {
            plain(&at)?;
        }
    }
    Ok(folder.to_path_buf())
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

/// What Glasscode files of a storyboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    pub title: String,
    /// `remember`: the one sentence the film teaches.
    pub teaches: String,
    /// `length`: how many seconds it is meant to take.
    pub length: Option<f64>,
}

/// Read them. The engine judges the storyboard itself (`lint`).
pub fn words(storyboard: &Path) -> Result<Words, String> {
    let text = std::fs::read_to_string(storyboard).map_err(|error| format!("{} could not be read: {error}.", storyboard.display()))?;
    let value: Value = serde_json::from_str(&text).map_err(|error| format!("{} is not valid JSON: {error}.", storyboard.display()))?;
    let line = |name: &str| value[name].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let title = Some(line("title")).filter(|title| !title.is_empty()).ok_or_else(|| format!("{} has no title.", storyboard.display()))?;
    Ok(Words { title, teaches: line("remember"), length: value["length"].as_f64() })
}

#[cfg(test)]
mod tests {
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
    fn link(link: &Path, target: &Path) {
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
        assert_eq!(scratch(&storyboard).as_deref(), Ok(storyboard.parent().unwrap()));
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
        // What the engine would write through.
        link(&storyboard.with_file_name("voice"), &outside);
        assert!(scratch(&storyboard).unwrap_err().contains("is a link"));
        // The worktree may be reached by another name: that is the person's own.
        let named = home.path().join("named");
        link(&named, &worktree);
        let below = storyboard.strip_prefix(&worktree).unwrap();
        assert_eq!(find(&worktree, &named.join(below)), Ok(storyboard));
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
        let (_home, _, storyboard) = worktree();
        let read = |text: &str| {
            std::fs::write(&storyboard, text).unwrap();
            words(&storyboard)
        };
        assert_eq!(read(r#"{"title":"The cache\n that lied","remember":"a cache never knows","length":60}"#), Ok(Words { title: "The cache that lied".into(), teaches: "a cache never knows".into(), length: Some(60.0) }));
        assert_eq!(read(r#"{"title":"T","remember":7}"#), Ok(Words { title: "T".into(), ..Words::default() }));
        assert!(read(r#"{"title":" "}"#).unwrap_err().ends_with("has no title."));
        assert!(read("{").unwrap_err().contains("is not valid JSON"));
    }
}
