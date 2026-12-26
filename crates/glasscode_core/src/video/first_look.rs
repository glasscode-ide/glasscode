//! "Show me the storyboard first" (docs/show-me-how-design.md, 6.9): a film whose storyboard the
//! person sees before anything of it is recorded.
//!
//! The render waits here for the person's word, and the window gives it. There are three ends: they
//! agree and it is filmed, they ask for a change and the render ends with their words, or somebody
//! stops the job. The wait has no time limit: only a person ends it, or whoever asked for the film.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::ops::job::Job;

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

#[derive(Debug, Default)]
enum State {
    /// Its pictures are being drawn.
    #[default]
    Drawing,
    /// The person has it before them; how long the film will run, in seconds.
    Waits(f64),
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

    /// Whether it waits for the person now, and how long the film will run, in seconds.
    pub fn waits(&self) -> Option<f64> {
        match *self.state() {
            State::Waits(seconds) => Some(seconds),
            _ => None,
        }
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

    /// Wait for the person's word on a film of `seconds`; None when the job was stopped. `keep` is
    /// called now and then: the files the film is made of must still be there after a night.
    pub(super) fn wait(&self, seconds: f64, job: &Job, keep: impl Fn()) -> Option<Said> {
        *self.state() = State::Waits(seconds);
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
        let waiter = std::thread::spawn({
            let (look, job) = (look.clone(), job.clone());
            move || look.wait(61., &job, || {})
        });
        while look.waits().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(look.waits(), Some(61.));
        assert!(look.say(Said::Change("shorter".into())));
        assert!(!look.say(Said::Render), "the first word counts");
        assert_eq!(waiter.join().unwrap(), Some(Said::Change("shorter".into())));
        assert!(!look.say(Said::Render) && look.waits().is_none());
    }
}
