//! The folder the engine works in: the app's own, `show-me-how/work/<name>/`, one for each folder a
//! storyboard lies in.
//!
//! A session writes its worktree at any time, also while the engine runs with the person's rights.
//! What the engine reads or writes there could be a link a moment later, to any file of the
//! person's. So the engine never works in a worktree:
//!
//! - **In** go the storyboard, as it was read once, and the pictures it names, each through an open
//!   that follows no link. Every call gets them in a `take-<id>` folder of its own, which goes when
//!   the call ends: a contact sheet drawn meanwhile does not change what a film is made of.
//! - **Out** comes the contact sheet, beside the session's storyboard. A film goes to
//!   [`super::films`].
//! - **The recordings stay**, in `voice/`. The engine names them by what is said, so a film made
//!   again after a small change records only what is new. They go with the folder, when the film is
//!   done with ([`remove`]) or nothing was made from it for a week ([`sweep`]).
//!
//! Every function reads or writes the disk: call them from a background task.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::storyboard::{self, SHEET, Storyboard};
use super::{Failure, films};
use crate::{paths, sys};

/// The most one picture, and all of a storyboard, may hold.
const PICTURE: u64 = 20 * 1024 * 1024;
const PICTURES: u64 = 100 * 1024 * 1024;
/// How long a folder is kept after its last use, and a take whose Glasscode was closed.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const TAKE_KEPT: Duration = Duration::from_secs(24 * 60 * 60);
const TAKE: &str = "take-";
/// In the name of a folder that was moved aside to be removed ([`retire`]).
const ASIDE: &str = ".gone-";

fn home(root: &Path) -> PathBuf {
    root.join("show-me-how").join("work")
}

/// The app's folder for the storyboards in `folder` of `worktree`: always the same, by a name that
/// says nothing of the project.
pub fn folder(root: &Path, worktree: &Path, folder: &Path) -> PathBuf {
    let below = paths::below(worktree, folder).unwrap_or_else(|| folder.to_path_buf());
    let whole = sys::clean_path(&worktree.join(below)).to_string_lossy().into_owned();
    home(root).join(crate::effects::short_hash(&if cfg!(any(target_os = "macos", windows)) { whole.to_lowercase() } else { whole }))
}

/// The takes that are in use. A computer that sleeps for days wakes with files that look old, and the
/// film that waits for the person says only later that they are its own ([`Work::keep`]).
static IN_USE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn in_use() -> MutexGuard<'static, Vec<PathBuf>> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One call of the engine: the files it gets, in a folder that goes with this.
pub struct Work {
    /// Where the recordings and the half-made files are: the engine's `--scratch`.
    pub scratch: PathBuf,
    /// The copy the engine reads.
    pub storyboard: PathBuf,
    /// What Glasscode reads of it.
    pub read: Storyboard,
    take: PathBuf,
    worktree: PathBuf,
}

impl Work {
    /// Read the storyboard that `storyboard::find` found in `worktree`, and put a copy where the
    /// engine works. `pictures`: with those it names; nothing is drawn for a `lint`.
    pub fn begin(root: &Path, worktree: &Path, storyboard: &Path, pictures: bool) -> Result<Work, String> {
        let read = storyboard::read(worktree, storyboard)?;
        let beside = storyboard.parent().unwrap_or(storyboard);
        let scratch = folder(root, worktree, beside);
        let take = scratch.join(format!("{TAKE}{}", crate::model::new_id()));
        in_use().push(take.clone());
        let work = Work { storyboard: take.join("storyboard.json"), scratch, read, take, worktree: worktree.to_path_buf() };
        let put = |file: &Path, bytes: &[u8]| {
            let made = std::fs::create_dir_all(file.parent().unwrap_or(file)).and_then(|()| std::fs::write(file, bytes));
            made.map_err(|error| format!("{} could not be written: {error}.", file.display()))
        };
        put(&work.storyboard, &work.read.bytes)?;
        let mut left = PICTURES;
        for picture in if pictures { work.read.pictures()? } else { Vec::new() } {
            // The engine says which one is missing, and whether it matters.
            let Some(bytes) = storyboard::own_bytes(worktree, &beside.join(&picture), PICTURE)? else { continue };
            left = left.checked_sub(bytes.len() as u64).ok_or_else(|| format!("The pictures of {} are larger than {} MB together.", storyboard.display(), PICTURES / 1024 / 1024))?;
            put(&work.take.join(&picture), &bytes)?;
        }
        Ok(work)
    }

    /// The folder of the session's storyboard.
    fn beside(&self) -> &Path {
        self.read.path.parent().unwrap_or(&self.read.path)
    }

    /// Where the engine draws the contact sheet.
    pub fn sheet(&self) -> PathBuf {
        self.take.join(SHEET)
    }

    /// Put the drawn sheet beside the session's storyboard; its path there.
    pub fn hand_out_sheet(&self) -> Result<PathBuf, String> {
        let place = self.beside().join(SHEET);
        let below = paths::below(&self.worktree, &place).unwrap_or_default();
        std::fs::read(self.sheet()).and_then(|bytes| sys::write_inside(&self.worktree, &below, &bytes)).map_err(|error| format!("The contact sheet could not be put at {}: {error}.", place.display()))?;
        Ok(place)
    }

    /// What the engine says, with the session's folder where it names the copy's: "image x.png not
    /// found" is about the session's folder.
    pub fn own_words(&self, text: &str) -> String {
        text.replace(&*self.take.to_string_lossy(), &self.beside().to_string_lossy())
    }

    /// The engine's warnings without the one that is not true of this storyboard: that it is too long,
    /// when it is as long as it says itself.
    pub fn own_warnings(&self, warnings: Vec<String>) -> Vec<String> {
        let length = self.read.length();
        warnings.into_iter().filter(|warning| !length.is_some_and(|length| super::says_too_long(warning, length))).map(|warning| self.own_words(&warning)).collect()
    }

    pub fn own_failure(&self, failure: Failure) -> Failure {
        let list = |texts: Vec<String>| texts.iter().map(|text| self.own_words(text)).collect();
        match failure {
            Failure::Storyboard { errors, warnings } => Failure::Storyboard { errors: list(errors), warnings: self.own_warnings(warnings) },
            Failure::Refused(why) => Failure::Refused(self.own_words(&why)),
            Failure::NoAnswer(why) => Failure::NoAnswer(self.own_words(&why)),
            other => other,
        }
    }

    /// Say that this is still in use, for a film that waits: [`sweep`] goes by when something was last
    /// put into a folder.
    pub fn keep(&self) {
        for folder in [&self.scratch, &self.take] {
            let mark = folder.join("in-use");
            if let Err(error) = std::fs::write(&mark, "").and_then(|()| std::fs::remove_file(&mark)) {
                log::warn!("films: {} may be cleaned while a film waits: {error}", folder.display());
            }
        }
    }

    /// Remove what a stopped engine leaves beside the recordings: `movie-<n>.mp4` and
    /// `mix-<n>.wav`, named by its process. Only for the one render that runs: another's look the
    /// same. The recordings stay: the next try needs them.
    pub fn clear_half_made(&self) {
        for entry in std::fs::read_dir(&self.scratch).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if (name.starts_with("movie-") || name.starts_with("mix-"))
                && let Err(error) = films::remove(&entry.path(), films::LET_GO)
            {
                log::warn!("films: {} could not be removed: {error}", entry.path().display());
            }
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        clear(&self.take);
        in_use().retain(|take| *take != self.take);
    }
}

/// Remove the app's folder for the storyboards in `folder`, recordings and all: its film is made,
/// or the session's own folder goes.
pub fn remove(root: &Path, worktree: &Path, folder: &Path) {
    clear(&self::folder(root, worktree, folder));
}

/// Remove the folders nothing was made from for a week, and the takes of a Glasscode that was closed
/// while the engine ran.
pub fn sweep(root: &Path) {
    let inside = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect::<Vec<_>>();
    for folder in inside(&home(root)) {
        // One whose Glasscode was closed while it was being removed.
        if folder.file_name().is_some_and(|name| name.to_string_lossy().contains(ASIDE)) {
            clear(&folder);
            continue;
        }
        if unused(&folder, KEPT) {
            retire(&folder);
            continue;
        }
        let left = |at: &PathBuf| at.file_name().is_some_and(|name| name.to_string_lossy().starts_with(TAKE)) && unused(at, TAKE_KEPT);
        inside(&folder).iter().filter(|at| left(at)).for_each(|at| clear(at));
    }
}

/// Whether nothing was made from it for so long: a folder's own time is that of the last take in it.
fn unused(at: &Path, kept: Duration) -> bool {
    !in_use().iter().any(|take| take.starts_with(at)) && std::fs::metadata(at).and_then(|meta| meta.modified()).is_ok_and(|used| used.elapsed().is_ok_and(|ago| ago > kept))
}

/// Remove a folder that was found unused. A preview can begin in it at that very moment, and would
/// lose its files one by one. So the folder is moved aside first, where none begins, and looked at once
/// more: one that was used since goes back. Windows does not move a folder with an open file in it,
/// and it stays then.
fn retire(folder: &Path) {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let aside = folder.with_file_name(format!("{name}{ASIDE}{}", crate::model::new_id()));
    if let Err(error) = std::fs::rename(folder, &aside) {
        log::warn!("films: {} is in use, or could not be moved: {error}", folder.display());
        return;
    }
    if !unused(&aside, KEPT) && std::fs::rename(&aside, folder).is_ok() {
        return;
    }
    clear(&aside);
}

fn clear(folder: &Path) {
    if let Err(error) = sys::remove_dir_all(folder)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("films: {} could not be removed: {error}", folder.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root with one work folder in it that has a recording and was last used `ago`.
    fn used(ago: Duration) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let folder = folder(root.path(), Path::new("shop"), Path::new("shop/.show-me-how/a-video"));
        std::fs::create_dir_all(folder.join("voice")).unwrap();
        std::fs::write(folder.join("voice").join("one.wav"), "one").unwrap();
        filetime::set_file_mtime(&folder, filetime::FileTime::from_system_time(std::time::SystemTime::now() - ago)).unwrap();
        (root, folder)
    }

    #[test]
    fn a_folder_nothing_was_made_from_for_a_week_goes() {
        let (root, folder) = used(KEPT + Duration::from_secs(60));
        // Half gone, when Glasscode was closed.
        std::fs::create_dir(home(root.path()).join(format!("0123{ASIDE}4567"))).unwrap();
        sweep(root.path());
        assert!(!folder.exists());
        assert_eq!(std::fs::read_dir(home(root.path())).unwrap().count(), 0);
        let (root, folder) = used(KEPT / 2);
        sweep(root.path());
        assert!(folder.join("voice").join("one.wav").is_file());
    }

    /// The computer slept for a week while a film waited for the person: its files look old, and are
    /// still in use.
    #[test]
    fn a_take_that_is_in_use_stays_however_old_it_looks() {
        let (root, worktree) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let beside = worktree.path().join(storyboard::FOLDER).join("a-video");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::write(beside.join("storyboard.json"), "{}").unwrap();
        let work = Work::begin(root.path(), worktree.path(), &beside.join("storyboard.json"), false).unwrap();
        let long_ago = |at: &Path, ago: Duration| filetime::set_file_mtime(at, filetime::FileTime::from_system_time(std::time::SystemTime::now() - ago)).unwrap();
        for (take, folder) in [(TAKE_KEPT * 2, Duration::ZERO), (KEPT * 2, KEPT * 2)] {
            long_ago(&work.take, take);
            long_ago(&work.scratch, folder);
            sweep(root.path());
            assert!(work.storyboard.is_file(), "{take:?}, {folder:?}");
        }
        // One that a closed Glasscode left behind goes.
        let left = work.scratch.join(format!("{TAKE}left"));
        std::fs::create_dir(&left).unwrap();
        long_ago(&left, TAKE_KEPT * 2);
        sweep(root.path());
        assert!(!left.exists() && work.storyboard.is_file());
        let scratch = work.scratch.clone();
        drop(work);
        long_ago(&scratch, KEPT * 2);
        sweep(root.path());
        assert!(!scratch.exists());
    }

    /// A preview began in it after the look that found it unused.
    #[test]
    fn a_folder_that_was_used_since_the_look_stays() {
        let (root, folder) = used(Duration::ZERO);
        retire(&folder);
        assert!(folder.join("voice").join("one.wav").is_file());
        assert_eq!(std::fs::read_dir(home(root.path())).unwrap().count(), 1);
    }

    /// The same, when the preview has a file of it open: nothing beside that file goes either.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_in_it_stays_whole() {
        let (root, folder) = used(KEPT + Duration::from_secs(60));
        let open = std::fs::File::create(folder.join("voice").join("two.wav")).unwrap();
        sweep(root.path());
        assert!(folder.join("voice").join("one.wav").is_file());
        drop(open);
        sweep(root.path());
        assert!(!folder.exists());
    }
}
