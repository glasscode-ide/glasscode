//! Who reads a film: the Gemini key, what the person chose in Settings › Integrations › Show me
//! how, and the one place a voice is chosen ([`choose`]; docs/show-me-how-design.md, 6.5).
//!
//! The key is the person's, pasted once, and it lives in the system's keychain: it is in no file,
//! no reply and no log, and the engine gets it only for a film that Gemini reads (`proc`). One in
//! the environment of the person's shell is another program's, and is not used.
//!
//! What Gemini reads leaves this computer, so a project that stays here is never read by it.
//!
//! The keychain can ask the person something, and the check of a key goes to the internet: call
//! [`key`], [`save_key`], [`forget_key`], [`probe`], [`for_film`] and [`stays_here`] from a
//! background task.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use super::Tts;
use super::films::Length;
use crate::{gate, identity, keychain, net, paths};

/// Where a person makes a free key.
pub const KEY_PAGE: &str = "https://aistudio.google.com/apikey";
pub(crate) const KEYCHAIN_SERVICE: &str = "Glasscode Gemini";
pub(crate) const KEYCHAIN_ACCOUNT: &str = "api-key";
/// One line of Gemini's list of models: it needs a good key, and it costs none of the day's free
/// recordings.
const PROOF: &str = "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1";

// ----- what the person chose -------------------------------------------------------------------

/// Who is to read a film: `--voice`, and the default in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reader {
    /// Where it can: without a key, this computer's voice.
    #[default]
    Gemini,
    /// This computer's own voice.
    System,
    /// Text on screen, and music.
    None,
}

impl Reader {
    pub const ALL: [Reader; 3] = [Reader::Gemini, Reader::System, Reader::None];

    /// Its word on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Reader::Gemini => "gemini",
            Reader::System => "system",
            Reader::None => "none",
        }
    }

    /// Its name on a button.
    pub fn label(self) -> &'static str {
        match self {
            Reader::Gemini => "Gemini",
            Reader::System => "This computer's voice",
            Reader::None => "None",
        }
    }

    /// What `--voice` says, if it was given.
    pub fn asked(word: Option<&str>) -> Result<Option<Reader>, String> {
        let Some(word) = word else { return Ok(None) };
        let word = word.trim().to_lowercase();
        Reader::ALL.into_iter().find(|reader| reader.key() == word).map(Some).ok_or_else(|| format!("--voice is gemini, system or none (not {word})."))
    }

    /// The voice for a command that only looks at the storyboard. No line is recorded for it, so it
    /// gets no key, and the engine refuses to look for Gemini without one: this computer's voice
    /// stands in, as both are heard. Without a voice every line must be on the screen, which the
    /// engine then checks.
    pub fn to_look(self) -> Tts {
        match self {
            Reader::Gemini | Reader::System => Tts::System,
            Reader::None => Tts::Silent,
        }
    }
}

/// How the narrator speaks: the engine's tones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Narrator {
    #[default]
    Sarcastic,
    Documentary,
    Noir,
    Hype,
    Corporate,
    Bedtime,
    Plain,
}

impl Narrator {
    pub const ALL: [Narrator; 7] = [Narrator::Sarcastic, Narrator::Documentary, Narrator::Noir, Narrator::Hype, Narrator::Corporate, Narrator::Bedtime, Narrator::Plain];

    /// The engine's word for it, and `--tone`'s.
    pub fn key(self) -> &'static str {
        match self {
            Narrator::Sarcastic => "sarcastic",
            Narrator::Documentary => "documentary",
            Narrator::Noir => "noir",
            Narrator::Hype => "hype",
            Narrator::Corporate => "corporate",
            Narrator::Bedtime => "bedtime",
            Narrator::Plain => "plain",
        }
    }

    /// Its name on a button.
    pub fn label(self) -> &'static str {
        match self {
            Narrator::Sarcastic => "Sarcastic",
            Narrator::Documentary => "Nature documentary",
            Narrator::Noir => "Noir detective",
            Narrator::Hype => "Sports commentator",
            Narrator::Corporate => "Corporate",
            Narrator::Bedtime => "Bedtime story",
            Narrator::Plain => "Plain",
        }
    }

    pub fn parse(word: &str) -> Option<Narrator> {
        Narrator::ALL.into_iter().find(|narrator| narrator.key().eq_ignore_ascii_case(word.trim()))
    }
}

/// How films are made unless the person says otherwise (in `state.json`; the key is not here).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Kept")]
pub struct FilmDefaults {
    pub voice: Reader,
    pub narrator: Narrator,
    /// Not under its old name ([`Kept::length`]), and not at all while nobody set one.
    #[serde(rename = "film_length", skip_serializing_if = "Length::is_auto")]
    pub length: Length,
    /// The narrator's words are not written in the picture: they are a subtitles file beside it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub captions_off: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub music_off: bool,
    /// The film waits until the person has seen its storyboard.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub storyboard_first: bool,
}

/// [`FilmDefaults`] as the file has them.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Kept {
    voice: Reader,
    narrator: Narrator,
    film_length: Option<Length>,
    /// From before a film could be as long as it needs. "standard" was the default then and was
    /// written with every save, so it does not say that anyone chose it, and who did not choose gets
    /// today's default. The other lengths were chosen.
    length: Option<Length>,
    captions_off: bool,
    music_off: bool,
    storyboard_first: bool,
}

impl From<Kept> for FilmDefaults {
    fn from(kept: Kept) -> FilmDefaults {
        let length = kept.film_length.or(kept.length.filter(|length| *length != Length::Standard)).unwrap_or_default();
        FilmDefaults { voice: kept.voice, narrator: kept.narrator, length, captions_off: kept.captions_off, music_off: kept.music_off, storyboard_first: kept.storyboard_first }
    }
}

// ----- the key ---------------------------------------------------------------------------------

/// The key as Gemini takes it: without white space around it, and None for a text that is no key.
/// It goes into a line of a request, so nothing in it may end that line.
fn whole(key: &str) -> Option<String> {
    let key = key.trim();
    (!key.is_empty() && key.bytes().all(|byte| byte.is_ascii_graphic())).then(|| key.to_string())
}

/// Where the key is.
enum Place {
    Keychain,
    /// For a check copy that is told so: the person's own key is another's.
    File(PathBuf),
    /// For a test, which never reaches the person's keychain.
    Memory,
}

static IN_A_TEST: Mutex<Option<String>> = Mutex::new(None);

fn place() -> Place {
    if paths::testing() { Place::Memory } else { check_copy("GLASSCODE_GEMINI_KEY_FILE").map_or(Place::Keychain, |file| Place::File(file.into())) }
}

fn in_a_test() -> MutexGuard<'static, Option<String>> {
    IN_A_TEST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a check copy (a debug build) is told by its environment. A Glasscode that people are given
/// reads none of it.
fn check_copy(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { std::env::var(name).ok().filter(|value| !value.is_empty()) } else { None }
}

/// The saved key.
pub fn key() -> Option<String> {
    let saved = match place() {
        Place::Keychain => keychain::read(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT),
        Place::File(file) => std::fs::read_to_string(file).ok(),
        Place::Memory => in_a_test().clone(),
    };
    whole(&saved?)
}

/// Keep a key that [`probe`] found good.
pub fn save_key(key: &str) -> anyhow::Result<()> {
    let Some(key) = whole(key) else { bail!("{NO_KEY}") };
    match place() {
        Place::Keychain => keychain::write(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, &key).with_context(|| format!("The key could not be saved to {}", keychain::NAME))?,
        Place::File(file) => std::fs::write(file, key)?,
        Place::Memory => *in_a_test() = Some(key),
    }
    Ok(())
}

pub fn forget_key() {
    match place() {
        Place::Keychain => keychain::delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT),
        Place::File(file) => drop(std::fs::remove_file(file)),
        Place::Memory => *in_a_test() = None,
    }
}

const NO_KEY: &str = "That does not look like a Gemini key.";

/// Ask Gemini once whether it takes this key; the error is for the person, and says nothing of the
/// key. curl gets the key on its input, as Linear's does: `ureq` would write it to a debug log. It
/// goes to this address and to no other, whatever the person's own curl settings say.
pub fn probe(key: &str) -> Result<(), String> {
    probe_at(check_copy("GLASSCODE_GEMINI_API").as_deref().unwrap_or(PROOF), key)
}

fn probe_at(url: &str, key: &str) -> Result<(), String> {
    let key = whole(key).ok_or(NO_KEY)?;
    match net::http_without_settings("GET", url, &[("x-goog-api-key", key.clone())], None) {
        Ok((status, body)) => verdict(status, &String::from_utf8_lossy(&body)),
        Err(error) => {
            log::warn!("the Gemini key could not be checked: {}", format!("{error:#}").replace(&key, "(the key)"));
            Err("Gemini could not be reached. Check the internet connection, then try again.".into())
        }
    }
}

/// What Gemini's answer means. Its own words are not passed on: they are for programmers.
fn verdict(status: u16, body: &str) -> Result<(), String> {
    let why = match status {
        200 => return Ok(()),
        // Google answers a wrong key with 400.
        401 => "Gemini does not know this key. Copy the whole key and paste it again.",
        400 if body.contains("API_KEY_INVALID") || body.contains("API key not valid") => "Gemini does not know this key. Copy the whole key and paste it again.",
        400 if body.contains("FAILED_PRECONDITION") => "Google does not offer Gemini's free keys where you are.",
        403 => "Google does not let this key use Gemini. Make a new one and paste that.",
        429 => "Gemini has had too many requests with this key. Try again in a few minutes.",
        500.. => "Gemini has a problem of its own just now. Try again later.",
        _ => return Err(format!("Gemini gave an answer Glasscode does not know ({status}). Try again later.")),
    };
    Err(why.into())
}

// ----- the choice ------------------------------------------------------------------------------

/// Who reads a film, and why it is not Gemini when it was to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub tts: Tts,
    pub not_gemini: Option<NotGemini>,
}

/// Why this computer's voice reads what Gemini was to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotGemini {
    /// The project's rules. A key changes nothing.
    #[error("This project stays on this computer, and Gemini would get what the narrator says. So this computer's voice reads it.")]
    StaysHere,
    #[error("There is no Gemini key yet, so this computer's voice reads it. You can add one in Settings › Integrations › Show me how.")]
    NoKey,
}

/// The one place a voice is chosen: the one that was `asked` for, else the `default`. Gemini reads
/// only with a `key`, and never for a project that `stays_here`. Without a key the default is this
/// computer's voice, so its absence is a reason only for who asked for Gemini by name.
pub fn choose(asked: Option<Reader>, default: Reader, key: Option<String>, stays_here: bool) -> Voice {
    let key = key.as_deref().and_then(whole);
    let instead = |why: Option<NotGemini>| Voice { tts: Tts::System, not_gemini: why };
    match asked.unwrap_or(default) {
        Reader::System => instead(None),
        Reader::None => Voice { tts: Tts::Silent, not_gemini: None },
        Reader::Gemini if stays_here => instead((asked.is_some() || key.is_some()).then_some(NotGemini::StaysHere)),
        Reader::Gemini => match key {
            Some(key) => Voice { tts: Tts::Gemini { key }, not_gemini: None },
            None => instead(asked.map(|_| NotGemini::NoKey)),
        },
    }
}

/// Who reads one film, settled when its engine is about to start. Its render may wait for hours first,
/// for the person or for its turn, and what holds then counts.
pub struct Chooser {
    choose: Box<dyn Fn() -> Voice + Send + Sync>,
    chosen: OnceLock<Voice>,
}

impl Chooser {
    pub fn new(choose: impl Fn() -> Voice + Send + Sync + 'static) -> Arc<Chooser> {
        Arc::new(Chooser { choose: Box::new(choose), chosen: OnceLock::new() })
    }

    pub(super) fn choose(&self) -> &Voice {
        self.chosen.get_or_init(|| (self.choose)())
    }

    /// None when the render ended before that.
    pub fn chosen(&self) -> Option<&Voice> {
        self.chosen.get()
    }
}

/// [`choose`] for a film of `project` (its id in the app). The keychain is read only when Gemini
/// may read the film.
pub fn for_film(asked: Option<Reader>, default: Reader, project: Option<&str>) -> Voice {
    if asked.unwrap_or(default) == Reader::Gemini { choose(asked, default, key(), stays_here(project)) } else { choose(asked, default, None, false) }
}

/// Whether nothing of the project may leave this computer. One that has no key yet, and a film of
/// no project, go by the default rules, as for the server (`switch::local_only_projects`). It reads
/// the disk and not what the window holds, which knows no project in its first moments. Rules that
/// cannot be read could say so, and then it stays.
pub fn stays_here(project: Option<&str>) -> bool {
    use crate::store::Store as _;
    let authority = gate::load();
    if authority.approved.is_none() && !authority.problems.is_empty() {
        return true;
    }
    let Some(project) = project else { return authority.policy.default.local_only };
    let (Ok(machine), Ok(projects)) = (paths::MachineId::this(), identity::Projects::load()) else { return true };
    projects.key_of(&machine, project).map_or(&authority.policy.default, |key| authority.policy.of(key)).local_only
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;
    use crate::gate::{Policy, ProjectPolicy};
    use crate::memstore::tests_support::Scratch;
    use crate::ops;
    use crate::settings;

    const KEY: &str = "AIza-the-persons-own";

    /// Google in small, on this computer, for one request: its address, and what it was asked.
    fn google(status: u16, body: &str) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1beta/models?pageSize=1", listener.local_addr().unwrap());
        let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let asked = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let head = BufReader::new(&stream).lines().map(Result::unwrap).take_while(|line| !line.is_empty()).collect();
            (&stream).write_all(reply.as_bytes()).unwrap();
            head
        });
        (url, asked)
    }

    #[test]
    fn a_key_is_asked_about_once_and_never_in_the_address() {
        let _scratch = Scratch::new();
        let (url, asked) = google(200, r#"{"models":[]}"#);
        assert_eq!(probe_at(&url, &format!(" {KEY}\n")), Ok(()));
        let head = asked.join().unwrap();
        assert_eq!(head[0], "GET /v1beta/models?pageSize=1 HTTP/1.1");
        assert!(head.contains(&format!("x-goog-api-key: {KEY}")), "{head:?}");

        // A refusal, as Google words it.
        let (url, asked) = google(400, &json!({ "error": { "code": 400, "message": format!("API key not valid: {KEY}"), "status": "INVALID_ARGUMENT", "details": [{ "reason": "API_KEY_INVALID" }] } }).to_string());
        assert_eq!(probe_at(&url, KEY).unwrap_err(), "Gemini does not know this key. Copy the whole key and paste it again.");
        asked.join().unwrap();

        // Nobody listens there any more.
        assert_eq!(probe_at(&url, KEY).unwrap_err(), "Gemini could not be reached. Check the internet connection, then try again.");
    }

    #[test]
    fn a_key_goes_nowhere_else_whatever_the_persons_curl_settings_say() {
        let _scratch = Scratch::new();
        let settings = tempfile::tempdir().unwrap();
        for name in [".curlrc", "_curlrc"] {
            std::fs::write(settings.path().join(name), "location\n").unwrap();
        }
        let before = std::env::var_os("CURL_HOME");
        // SAFETY: the core tests run one at a time (`--test-threads=1`).
        unsafe { std::env::set_var("CURL_HOME", settings.path()) };
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (url, to) = (format!("http://{}/", listener.local_addr().unwrap()), elsewhere.local_addr().unwrap());
        let google = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            for line in BufReader::new(&stream).lines().map(Result::unwrap) {
                if line.is_empty() {
                    break;
                }
            }
            write!(&stream, "HTTP/1.1 302 Found\r\nLocation: http://{to}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        // A curl that followed would wait for an answer there: one that ends the wait at once.
        let (over, stop) = std::sync::mpsc::channel::<()>();
        let followed = std::thread::spawn(move || {
            loop {
                match elsewhere.accept() {
                    Ok(_) => return true,
                    Err(_) if stop.try_recv().is_ok() => return elsewhere.accept().is_ok(),
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        });
        let told = probe_at(&url, KEY);
        google.join().unwrap();
        over.send(()).ok();
        let followed = followed.join().unwrap();
        // SAFETY: as above.
        match before {
            Some(value) => unsafe { std::env::set_var("CURL_HOME", value) },
            None => unsafe { std::env::remove_var("CURL_HOME") },
        }
        assert!(!followed, "the key went on to another address");
        assert!(told.unwrap_err().contains("(302)"));
    }

    #[test]
    fn a_refusal_says_what_to_do_and_not_what_google_said() {
        assert_eq!(verdict(200, ""), Ok(()));
        let body = format!("{KEY} API_KEY_INVALID");
        let told = |status: u16, body: &str| verdict(status, body).unwrap_err();
        for status in [301, 400, 401, 403, 404, 418, 429, 500, 503] {
            let words = told(status, &body);
            assert!(!words.contains(KEY) && !words.contains("API_KEY") && words.ends_with('.'), "{status}: {words}");
        }
        assert_eq!(told(400, &body), told(401, ""));
        assert!(told(400, "FAILED_PRECONDITION").contains("where you are"));
        assert!(told(400, "something else").contains("(400)") && told(301, "").contains("(301)"));
        assert_ne!(told(403, ""), told(429, ""));
    }

    #[test]
    fn a_text_that_is_no_key_is_not_sent_and_not_kept() {
        let _scratch = Scratch::new();
        forget_key();
        for text in ["", "  \n", "two words", "AIza\nx-other: header", "clé"] {
            // Nothing listens at this address: a request would fail with other words.
            assert_eq!(probe_at("http://127.0.0.1:9/", text).unwrap_err(), NO_KEY, "{text:?}");
            assert_eq!(save_key(text).unwrap_err().to_string(), NO_KEY, "{text:?}");
            assert_eq!(key(), None);
        }
    }

    #[test]
    fn a_key_is_kept_until_it_is_forgotten() {
        let _scratch = Scratch::new();
        forget_key();
        assert_eq!(key(), None);
        save_key(&format!("  {KEY}\n")).unwrap();
        assert_eq!(key().as_deref(), Some(KEY));
        // White space is no key, whoever wrote it.
        *in_a_test() = Some(" \n".into());
        assert_eq!(key(), None);
        save_key(KEY).unwrap();
        forget_key();
        assert_eq!(key(), None);
    }

    /// Who was asked for, the default, whether there is a key, and whether the project stays here.
    #[test]
    fn gemini_reads_only_with_a_key_and_only_what_may_leave() {
        for asked in [None, Some(Reader::Gemini), Some(Reader::System), Some(Reader::None)] {
            for default in Reader::ALL {
                for key in [None, Some("  \n"), Some(KEY)] {
                    for stays_here in [false, true] {
                        let voice = choose(asked, default, key.map(str::to_string), stays_here);
                        let case = format!("{asked:?}, {default:?}, {key:?}, {stays_here}: {voice:?}");
                        let has_key = key == Some(KEY);
                        match asked.unwrap_or(default) {
                            Reader::System => assert_eq!(voice, Voice { tts: Tts::System, not_gemini: None }, "{case}"),
                            Reader::None => assert_eq!(voice, Voice { tts: Tts::Silent, not_gemini: None }, "{case}"),
                            Reader::Gemini if has_key && !stays_here => assert_eq!(voice, Voice { tts: Tts::Gemini { key: KEY.into() }, not_gemini: None }, "{case}"),
                            Reader::Gemini => {
                                assert_eq!(voice.tts, Tts::System, "{case}");
                                // The project's rules first: a key would not help it. Without a key,
                                // this computer's voice is simply the default.
                                let why = match (asked.is_some() || has_key, stays_here) {
                                    (false, _) => None,
                                    (true, true) => Some(NotGemini::StaysHere),
                                    (true, false) => Some(NotGemini::NoKey),
                                };
                                assert_eq!(voice.not_gemini, why, "{case}");
                            }
                        }
                        assert!(!case.contains(&format!("key: \"{KEY}")), "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_film_goes_by_the_rules_of_its_project_on_the_disk() {
        let _scratch = Scratch::new();
        let folder = tempfile::tempdir().unwrap();
        let bound = |id: &str| {
            let root = folder.path().join(id);
            std::fs::create_dir(&root).unwrap();
            match crate::memstore::bind_project(id, &root).unwrap() {
                identity::KeyMatch::Known(key) | identity::KeyMatch::New(key) => key,
                other => panic!("{other:?}"),
            }
        };
        let (home, _open) = (bound("p-home"), bound("p-open"));
        save_key(KEY).unwrap();
        // No rules yet: every project may.
        assert_eq!(for_film(None, Reader::Gemini, Some("p-home")).tts, Tts::Gemini { key: KEY.into() });

        let stays = ProjectPolicy { local_only: true, ..ProjectPolicy::default() };
        gate::approve(&Policy { projects: [(home, stays.clone())].into(), ..Policy::default() }).unwrap();
        assert_eq!(for_film(Some(Reader::Gemini), Reader::System, Some("p-home")), Voice { tts: Tts::System, not_gemini: Some(NotGemini::StaysHere) });
        for project in [Some("p-open"), Some("p-new"), None] {
            assert!(!stays_here(project), "{project:?}");
        }
        // One without a key yet, and a film of no project, go by the default.
        gate::approve(&Policy { default: stays, ..Policy::default() }).unwrap();
        assert!(stays_here(Some("p-new")) && stays_here(None));

        // Rules that cannot be read may say it.
        gate::approve(&Policy::default()).unwrap();
        assert!(!stays_here(Some("p-open")));
        std::fs::write(paths::authority_dir().join("projects.json"), "{").unwrap();
        assert!(stays_here(Some("p-open")));
        std::fs::write(paths::authority_dir().join("approved").join("policy.json"), "{").unwrap();
        assert!(stays_here(None));
        forget_key();
    }

    #[test]
    fn a_voice_is_named_as_the_command_line_names_it() {
        assert_eq!(Reader::asked(None), Ok(None));
        for reader in Reader::ALL {
            assert_eq!(Reader::asked(Some(&format!(" {} ", reader.key().to_uppercase()))), Ok(Some(reader)));
            assert_eq!(json!(reader), json!(reader.key()));
        }
        assert_eq!(Reader::asked(Some("loud")).unwrap_err(), "--voice is gemini, system or none (not loud).");
        assert_eq!(Reader::ALL.map(Reader::to_look), [Tts::System, Tts::System, Tts::Silent]);
    }

    /// The command line, the settings and the state's file say the same words.
    #[test]
    fn the_defaults_are_the_words_of_the_command_line() {
        let help = |arg: &str| ops::find("video.make").unwrap().args.iter().find(|spec| spec.name == arg).unwrap().help;
        let takes = |key: &str| match settings::find(key).unwrap().kind {
            settings::Type::Choice(words) => words.to_vec(),
            other => panic!("{other:?}"),
        };
        assert_eq!(takes("films.voice"), Reader::ALL.map(Reader::key));
        assert_eq!(takes("films.narrator"), Narrator::ALL.map(Narrator::key));
        assert_eq!(takes("films.length"), Length::ALL.map(Length::key));
        for narrator in Narrator::ALL {
            assert_eq!((json!(narrator), Narrator::parse(narrator.key())), (json!(narrator.key()), Some(narrator)));
            assert!(help("tone").contains(narrator.key()));
        }
        let chosen = FilmDefaults { voice: Reader::None, narrator: Narrator::Noir, length: Length::Long, captions_off: true, music_off: true, storyboard_first: true };
        assert_eq!(serde_json::from_value::<FilmDefaults>(json!(chosen)).unwrap(), chosen);
        assert_eq!(serde_json::from_value::<FilmDefaults>(json!({ "voice": "system" })).unwrap(), FilmDefaults { voice: Reader::System, ..FilmDefaults::default() });
    }

    /// Every save wrote a length before, chosen or not.
    #[test]
    fn a_length_nobody_chose_gives_way_to_the_new_default() {
        let read = |file: serde_json::Value| serde_json::from_value::<FilmDefaults>(file).unwrap();
        let older = |length: &str| read(json!({ "voice": "system", "narrator": "noir", "length": length }));
        assert_eq!(older("standard"), FilmDefaults { voice: Reader::System, narrator: Narrator::Noir, length: Length::Auto, ..FilmDefaults::default() });
        assert_eq!([older("quick").length, older("long").length, older("walkthrough").length], [Length::Quick, Length::Long, Length::Walkthrough]);
        // One that is chosen now stays, Standard too, and an earlier Glasscode finds no word it does not know.
        for length in Length::ALL {
            let kept = json!(FilmDefaults { length, ..FilmDefaults::default() });
            assert!(kept.get("length").is_none() && kept.get("film_length").is_none() == length.is_auto(), "{kept}");
            assert_eq!(read(kept).length, length);
        }
    }
}
