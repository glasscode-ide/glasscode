//! Settings › Integrations › Show me how: the Gemini key, and who reads films (the other defaults
//! are plain choices of `settings_ui.rs`; docs/show-me-how-design.md, 6.5).
//!
//! The keychain is asked in the background, when the section opens, and never while drawing: until
//! it has answered the card says "looking…". What was pasted goes from the field to Gemini, which
//! says whether the key is good, and then to the keychain; what is kept is never shown.

use gpui::{AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, div, prelude::*};
use glasscode_core::video::voice::{self, Reader};

use crate::settings_ui::{Frame, card, field_of};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::ui;
use crate::workspace::Workspace;

/// The Gemini key as the window knows it, and the field one is pasted into.
pub struct FilmKey {
    input: Entity<TextInput>,
    state: KeyState,
}

impl FilmKey {
    pub fn new(cx: &mut Context<Workspace>) -> FilmKey {
        let input = cx.new(|cx| TextInput::new("Your Gemini key", cx).mono().masked());
        cx.subscribe(&input, |this: &mut Workspace, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Submit) {
                this.film_key_save(cx);
            }
        })
        .detach();
        FilmKey { input, state: KeyState::default() }
    }

    /// Whether the keychain was asked and has answered.
    pub fn is_known(&self) -> bool {
        self.state.kept.is_some()
    }

    /// Whether there is a key; None until the keychain has answered.
    pub fn has_key(&self) -> Option<bool> {
        self.state.kept
    }
}

/// What is going on with the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    /// The keychain is asked whether there is one.
    Looking,
    /// Gemini is asked about the one that was pasted, and it is saved.
    Checking,
    Removing,
}

#[derive(Default)]
struct KeyState {
    /// Whether the keychain has one; None until it was asked.
    kept: Option<bool>,
    doing: Option<Doing>,
    /// Why the last Save or Remove did not do it.
    problem: Option<String>,
    /// Counts what was begun, so that an answer which something newer overtook is not taken.
    turn: u64,
}

impl KeyState {
    /// Begin something: its number, or None while the person's own Save or Remove runs. A look
    /// gives way to them.
    fn begin(&mut self, doing: Doing) -> Option<u64> {
        if self.doing.is_some_and(|now| now != Doing::Looking || doing == Doing::Looking) {
            return None;
        }
        if doing != Doing::Looking {
            self.problem = None;
        }
        self.doing = Some(doing);
        self.turn += 1;
        Some(self.turn)
    }

    /// What was begun as `turn` ended, and the keychain was asked again: whether it still counts.
    fn end(&mut self, turn: u64, kept: bool, problem: Option<String>) -> bool {
        if turn != self.turn {
            return false;
        }
        if self.doing.take() != Some(Doing::Looking) {
            self.problem = problem;
        }
        self.kept = Some(kept);
        true
    }

    fn words(&self) -> &'static str {
        match self.kept {
            Some(true) => "saved",
            Some(false) => "not set",
            None => "looking…",
        }
    }

    /// The voice that is lit: without a key, this computer's stands in for Gemini.
    fn reads(&self, chosen: Reader) -> Reader {
        if chosen == Reader::Gemini && self.kept == Some(false) { Reader::System } else { chosen }
    }

    /// Whether a click makes `reader` the default. This computer's voice can be chosen while it
    /// only stands in: then a key that is saved later does not change who reads.
    fn offers(&self, chosen: Reader, reader: Reader) -> bool {
        reader != chosen && (reader != Reader::Gemini || self.kept == Some(true))
    }

    /// What the row says of Gemini while there is no key.
    fn note(&self, chosen: Reader) -> Option<&'static str> {
        (self.kept == Some(false)).then_some(if chosen == Reader::Gemini { "Gemini reads once there is a key. Until then this computer's voice does." } else { "Gemini needs a key first." })
    }
}

impl Workspace {
    /// Ask the keychain, in the background, whether there is a key.
    pub(crate) fn film_key_look(&mut self, cx: &mut Context<Self>) {
        self.film_key_do(Doing::Looking, || Ok(()), cx);
    }

    /// Save what was pasted, once Gemini took it.
    fn film_key_save(&mut self, cx: &mut Context<Self>) {
        let pasted = self.film_key.input.read(cx).text();
        if pasted.trim().is_empty() {
            self.film_key.state.problem = Some("Paste the key first.".into());
            cx.notify();
            return;
        }
        self.film_key_do(
            Doing::Checking,
            move || {
                voice::probe(&pasted)?;
                voice::save_key(&pasted).map_err(|error| format!("{error:#}."))
            },
            cx,
        );
    }

    fn film_key_forget(&mut self, cx: &mut Context<Self>) {
        let forget = || {
            voice::forget_key();
            if voice::key().is_some() { Err(format!("The key could not be removed from {}.", crate::platform::secret_store())) } else { Ok(()) }
        };
        self.film_key_do(Doing::Removing, forget, cx);
    }

    /// Do `work` in the background, then ask the keychain what it holds now.
    fn film_key_do(&mut self, doing: Doing, work: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        let Some(turn) = self.film_key.state.begin(doing) else { return };
        cx.notify();
        let task = cx.background_spawn(async move {
            let done = work();
            (done, voice::key().is_some())
        });
        cx.spawn(async move |this, cx| {
            let (done, kept) = task.await;
            let _ = this.update(cx, |this, cx| {
                let saved = doing == Doing::Checking && done.is_ok();
                if !this.film_key.state.end(turn, kept, done.err()) {
                    return;
                }
                if saved {
                    this.film_key.input.update(cx, |input, cx| input.set_text("", cx));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The key's card: whether there is one, with Remove; without one, the two steps to it.
pub(crate) fn key_card(ws: &Workspace, title: &str, sentence: &'static str, cx: &mut Context<Workspace>) -> Frame {
    let state = &ws.film_key.state;
    let removing = state.doing == Some(Doing::Removing);
    let control = (state.kept == Some(true)).then(|| {
        if removing {
            ui::disabled_button("film-key-remove", "Removing…")
        } else {
            ui::button("film-key-remove", "Remove").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.film_key_forget(cx)))
        }
    });
    let mut frame = card(format!("{title}: {}", state.words()), sentence);
    if let Some(control) = control {
        frame = frame.control(control);
    }
    match state.kept {
        Some(false) => frame.body(key_steps(ws, cx)),
        _ => match &state.problem {
            Some(problem) => frame.body(refused(problem)),
            None => frame,
        },
    }
}

fn refused(problem: &str) -> Div {
    div().text_size(theme::sz(12.)).text_color(theme::removed()).child(problem.to_string())
}

/// How to get a key, and the field to paste it into. The Show me how tab shows them too, before the
/// first film (S7 of docs/show-me-how-slices.md).
pub(crate) fn key_steps(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let state = &ws.film_key.state;
    let step = |words: &'static str| div().flex().flex_wrap().items_center().gap(theme::sz(8.)).child(div().text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(words));
    let save = if state.doing == Some(Doing::Checking) {
        ui::disabled_button("film-key-save", "Checking…")
    } else {
        ui::primary_button("film-key-save", "Save").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.film_key_save(cx)))
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::sz(8.))
        .child(step("1. Make a free key.").child(ui::button("film-key-page", "Open Google AI Studio").on_click(|_: &ClickEvent, _, cx| crate::center::open_url(voice::KEY_PAGE, cx))))
        .child(step("2. Paste it here.").child(field_of(&ws.film_key.input, 320.)).child(save))
        .children(state.problem.as_deref().map(refused))
        .child(div().text_size(theme::sz(12.)).text_color(theme::card_soft_text()).child(format!("Save asks Gemini once whether the key is good, then keeps it in {}.", crate::platform::secret_store())))
        .into_any_element()
}

/// Who reads films. Gemini is grey until there is a key, and this computer's voice is lit in its
/// place then: it is the one a film gets (`voice::choose`).
pub(crate) fn voice_card(ws: &Workspace, title: &'static str, sentence: &'static str, cx: &mut Context<Workspace>) -> Frame {
    let state = &ws.film_key.state;
    let chosen = ws.state.film_defaults.voice;
    let lit = state.reads(chosen);
    let segments = Reader::ALL.map(|reader| {
        let segment = ui::segment(reader.key(), reader == lit, reader.label());
        if state.offers(chosen, reader) {
            segment.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.state.film_defaults.voice = reader;
                this.save();
                cx.notify();
            }))
        } else if reader == lit {
            segment
        } else {
            segment.opacity(0.5).cursor_default()
        }
    });
    let frame = card(title, sentence).control(div().id("film-voice").child(ui::segmented().children(segments)));
    match state.note(chosen) {
        Some(note) => frame.footer(note),
        None => frame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_looking_until_the_keychain_answered() {
        let mut state = KeyState::default();
        assert_eq!(state.words(), "looking…");
        let look = state.begin(Doing::Looking).unwrap();
        assert_eq!(state.begin(Doing::Looking), None, "it is asked once at a time");
        assert!(state.end(look, false, None));
        assert_eq!((state.words(), state.doing), ("not set", None));
        let look = state.begin(Doing::Looking).unwrap();
        assert_eq!(state.words(), "not set", "a second look changes nothing until it is answered");
        assert!(state.end(look, true, None) && state.words() == "saved");
    }

    #[test]
    fn a_key_that_is_refused_says_why_until_the_next_try() {
        let mut state = KeyState { kept: Some(false), ..KeyState::default() };
        let save = state.begin(Doing::Checking).unwrap();
        assert_eq!((state.begin(Doing::Checking), state.begin(Doing::Removing), state.begin(Doing::Looking)), (None, None, None), "one at a time");
        assert!(state.end(save, false, Some("Gemini does not know this key.".into())));
        assert_eq!((state.words(), state.problem.as_deref()), ("not set", Some("Gemini does not know this key.")));
        // The section opened again: the reason is still there.
        let look = state.begin(Doing::Looking).unwrap();
        assert!(state.end(look, false, None) && state.problem.is_some());
        let save = state.begin(Doing::Checking).unwrap();
        assert!(state.problem.is_none() && state.end(save, true, None) && state.words() == "saved");
    }

    #[test]
    fn a_look_that_a_save_overtook_is_not_taken() {
        let mut state = KeyState::default();
        let look = state.begin(Doing::Looking).unwrap();
        let save = state.begin(Doing::Checking).unwrap();
        assert!(!state.end(look, false, None), "it looked before the key was there");
        assert_eq!((state.kept, state.doing), (None, Some(Doing::Checking)));
        assert!(state.end(save, true, None) && state.kept == Some(true));
    }

    #[test]
    fn this_computers_voice_is_lit_where_gemini_has_no_key() {
        let state = |kept| KeyState { kept, ..KeyState::default() };
        assert_eq!([None, Some(false), Some(true)].map(|kept| state(kept).reads(Reader::Gemini)), [Reader::Gemini, Reader::System, Reader::Gemini]);
        for kept in [None, Some(false), Some(true)] {
            assert_eq!([Reader::System, Reader::None].map(|reader| state(kept).reads(reader)), [Reader::System, Reader::None]);
        }
        // It can be chosen there too, and Gemini only with a key.
        let offered = |kept, chosen| Reader::ALL.map(|reader| state(kept).offers(chosen, reader));
        assert_eq!(offered(Some(false), Reader::Gemini), [false, true, true]);
        assert_eq!(offered(None, Reader::System), [false, false, true]);
        assert_eq!(offered(Some(true), Reader::System), [true, false, true]);
        assert_ne!(state(Some(false)).note(Reader::Gemini), state(Some(false)).note(Reader::System));
        assert_eq!([None, Some(true)].map(|kept| state(kept).note(Reader::Gemini)), [None, None]);
    }
}
