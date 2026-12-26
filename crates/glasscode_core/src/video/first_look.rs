//! "Show me the storyboard first" (docs/show-me-how-design.md, 6.9): a film whose storyboard the
//! person sees before anything of it is recorded.
//!
//! The render waits here for the person's word, and the window gives it. There are three ends: they
//! agree and it is filmed, they ask for a change and the render ends with their words, or somebody
//! stops the job. The wait has no time limit: only a person ends it, or whoever asked for the film.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::ops::job::Job;

/// What a render says while it waits. Whoever follows it (`cli::follow`) stops there: the person may
/// take a day.
pub const WAITS: &str = "waiting for the person to look at the storyboard";

/// How often the wait looks whether the person said something.
const LOOK: Duration = Duration::from_millis(250);
/// How often it says that its files are still in use.
const KEEP: Duration = Duration::from_secs(60 * 60);

/// What the person says of a storyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// "Record and render".
    Render,
    /// What to change first, in their words.
    Change(String),
}

/// What the person decides on.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// How long the film will run.
    pub seconds: f64,
    /// Its contact sheet, drawn from the very storyboard the film is made of. It lies in the app's own
    /// folder, each time under another name: the one in the worktree is the session's, which can write
    /// another picture there while the person looks.
    pub sheet: PathBuf,
}

#[derive(Debug, Default)]
enum State {
    /// Its pictures are being drawn.
    #[default]
    Drawing,
    /// The person has it before them.
    Waits(Shown),
    Said(Said),
    /// The render goes on, or ended.
    Over,
}

/// One storyboard that is shown first. The render holds one end of it and the window the other.
#[derive(Debug, Default)]
pub struct FirstLook(Mutex<State>);

impl FirstLook {
    pub fn new() -> Arc<FirstLook> {
        Arc::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What waits for the person now.
    pub fn waits(&self) -> Option<Shown> {
        match &*self.state() {
            State::Waits(shown) => Some(shown.clone()),
            _ => None,
        }
    }

    /// Whether nothing was decided yet: its pictures are being drawn, or the person has it before them.
    pub fn undecided(&self) -> bool {
        matches!(*self.state(), State::Drawing | State::Waits(_))
    }

    /// The pictures are there: from now on it waits for the person's word.
    pub fn show(&self, shown: Shown) {
        *self.state() = State::Waits(shown);
    }

    /// The person's word. False when nothing waits for it: it was given already, or the render was
    /// stopped.
    pub fn say(&self, said: Said) -> bool {
        let mut state = self.state();
        let waits = matches!(*state, State::Waits(_));
        if waits {
            *state = State::Said(said);
        }
        waits
    }

    /// Wait for the person's word on what is `shown`; None when the job was stopped. `keep` is called now
    /// and then: the files the film is made of must still be there after a night.
    pub(super) fn wait(&self, shown: Shown, job: &Job, keep: impl Fn()) -> Option<Said> {
        self.show(shown);
        let mut kept = Instant::now();
        loop {
            {
                let mut state = self.state();
                if job.cancelled() {
                    *state = State::Over;
                    return None;
                }
                if matches!(*state, State::Said(_)) {
                    let State::Said(said) = std::mem::replace(&mut *state, State::Over) else { unreachable!("looked at above") };
                    return Some(said);
                }
            }
            if kept.elapsed() >= KEEP {
                keep();
                kept = Instant::now();
            }
            std::thread::sleep(LOOK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_counts_only_while_it_is_waited_for() {
        let (look, job) = (FirstLook::new(), Job::new());
        assert!(!look.say(Said::Render) && look.waits().is_none(), "the pictures are not there yet");
        assert!(look.undecided());
        let shown = Shown { seconds: 61., sheet: "take-1/sheet.png".into() };
        let waiter = std::thread::spawn({
            let (look, job, shown) = (look.clone(), job.clone(), shown.clone());
            move || look.wait(shown, &job, || {})
        });
        while look.waits().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(look.waits(), Some(shown));
        assert!(look.undecided());
        assert!(look.say(Said::Change("shorter".into())));
        assert!(!look.say(Said::Render), "the first word counts");
        assert_eq!(waiter.join().unwrap(), Some(Said::Change("shorter".into())));
        assert!(!look.say(Said::Render) && look.waits().is_none() && !look.undecided());
    }
}
