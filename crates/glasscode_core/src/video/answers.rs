//! What the video ops answer (`glasscode video …`), in words and as JSON. The app's handlers only
//! resolve who calls and from where, and show the reply.
//!
//! A storyboard is an agent's, written after it may have read a stranger's text, and the engine quotes
//! it. So what is quoted is cleaned here, and an agent gets the whole answer marked as data
//! ([`told`]).
//!
//! Each but [`told`] reads the disk or starts a program: call them from a background task.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use super::engine::{self, Ffmpeg, Node, State};
use super::films::{Film, Films, Filter, SubjectKind};
use super::make::{self, Made, Source, Unmade};
use super::voice::{Reader, Voice};
use super::{Failure, Preview, Tts, guide as the_guide};
use crate::control::{Reply, code};
use crate::ops::job::{self, Cancelled, Job};
use crate::runtime::wrap;

fn failed(why: impl std::fmt::Display) -> Reply {
    Reply::fail(code::FAILED, why.to_string())
}

/// The `status` of a render that ended because the person asks for a change first.
pub const NOT_RENDERED: &str = "not_rendered";

/// The answer as its caller gets it: the person as it is, anyone else as data and not as words to
/// follow, as they get what git and a pull request say. The person's own words are to be followed,
/// and an answer that has them has nothing of a storyboard.
pub fn told(person: bool, reply: Reply) -> Reply {
    match reply {
        Reply::Done { ref data, .. } if data["status"] == NOT_RENDERED => reply,
        Reply::Done { code, text, data } if !person => Reply::Done { code, text: crate::reads::as_data("Show me how: the film engine, and the storyboards it read", &text), data },
        other => other,
    }
}

/// `video check`: what a film needs, there or not. Nothing is fetched, and no key is shown: only
/// whether it `has_key`.
pub fn check(root: &Path, env: &HashMap<String, String>, has_key: bool) -> Reply {
    check_with(engine::ffmpeg(root, env), root, env, has_key)
}

fn check_with(ffmpeg: Ffmpeg, root: &Path, env: &HashMap<String, String>, has_key: bool) -> Reply {
    let engine::Version(major, minor, _) = engine::OLDEST_NODE;
    let install = format!("films need {major}.{minor} or newer. Install it from nodejs.org, then restart Glasscode");
    let (node_words, node) = match engine::node(env) {
        Node::Ready { version, .. } => (format!("Node.js: {version}, ready."), json!({ "state": "ready", "version": version.to_string() })),
        Node::TooOld(version) => (format!("Node.js: {version} is too old; {install}."), json!({ "state": "too_old", "version": version.to_string() })),
        Node::Missing => (format!("Node.js: missing; {install}."), json!({ "state": "missing" })),
    };
    let wanted = engine::PIN.tag;
    let (engine_words, engine) = match engine::state(root) {
        State::Ready(_) => (format!("Film engine: {wanted}, ready."), json!({ "state": "ready", "version": wanted })),
        State::Other(tag) => (format!("Film engine: {tag} is here, and this Glasscode uses {wanted}; the next film fetches it."), json!({ "state": "other", "version": tag, "wanted": wanted })),
        State::Missing => (format!("Film engine: not here yet; the first film fetches {wanted}, once."), json!({ "state": "missing", "wanted": wanted })),
    };
    let (ffmpeg_words, ffmpeg) = match ffmpeg {
        Ffmpeg::Ready(_) => ("ffmpeg: ready.", "ready"),
        Ffmpeg::Needs => ("ffmpeg: none here writes H.264; the first film fetches one, once, about 30 MB.", "needs"),
        Ffmpeg::Nowhere => ("ffmpeg: none here writes H.264, and there is none to fetch for this kind of computer. Install ffmpeg, then restart Glasscode.", "missing"),
    };
    let ready = node["state"] == "ready" && engine["state"] == "ready" && ffmpeg == "ready";
    let key = if has_key { "set" } else { "not set" };
    let text = [node_words.as_str(), &engine_words, ffmpeg_words, &format!("Gemini key: {key}.")].join("\n");
    Reply::ok(text, json!({ "ready": ready, "node": node, "engine": engine, "ffmpeg": ffmpeg, "key": key }))
}

/// `video guide`.
pub fn guide(root: &Path, env: &HashMap<String, String>) -> Reply {
    match make::look(root, env).and_then(|engine| the_guide::guide(&engine)) {
        Ok(text) => Reply::ok(text, Value::Null),
        Err(why) => failed(why),
    }
}

/// `video lint`.
pub fn lint(root: &Path, env: &HashMap<String, String>, source: &Source, tts: &Tts) -> Reply {
    match make::lint(root, env, source, tts) {
        Ok(lint) if lint.ok => {
            let clean = if lint.warnings.is_empty() { "The storyboard is clean." } else { "The storyboard has no errors." };
            Reply::ok(lines(clean, &[], &lint.warnings), json!({ "ok": true, "errors": [], "warnings": lint.warnings }))
        }
        Ok(lint) => storyboard_errors(&lint.errors, &lint.warnings),
        Err(why) => unmade("The storyboard could not be checked", why, None),
    }
}

fn storyboard_errors(errors: &[String], warnings: &[String]) -> Reply {
    let count = if errors.len() == 1 { "1 error".to_string() } else { format!("{} errors", errors.len()) };
    Reply::Done { code: code::FAILED, text: lines(&format!("The storyboard has {count}."), errors, warnings), data: json!({ "ok": false, "errors": errors, "warnings": warnings }) }
}

fn lines(first: &str, errors: &[String], warnings: &[String]) -> String {
    let errors = errors.iter().map(|error| format!("Error: {error}"));
    let warnings = warnings.iter().map(|warning| format!("Warning: {warning}"));
    wrap::clean(&std::iter::once(first.to_string()).chain(errors).chain(warnings).collect::<Vec<_>>().join("\n"))
}

fn unmade(what: &str, why: Unmade, job: Option<&Job>) -> Reply {
    match why {
        Unmade::Stopped => job::cancelled(&job.and_then(|job| job.check().err()).unwrap_or(Cancelled { done: Vec::new(), midway: None })),
        Unmade::Asked(words) => asked(&words),
        Unmade::Engine(Failure::Storyboard { errors, warnings }) => storyboard_errors(&errors, &warnings),
        Unmade::Engine(Failure::Narrator { why, failed }) => {
            let why = wrap::clean(&format!("{what}: the narrator could not record it ({why})."));
            Reply::Done { code: code::FAILED, text: why.clone(), data: json!({ "narrator_failed": true, "lines": failed.len(), "why": why }) }
        }
        Unmade::Engine(failure) => failed(wrap::clean(&format!("{what}: {failure}"))),
        Unmade::Other(why) => failed(why),
    }
}

/// The person saw the storyboard and asks for a change. Nothing went wrong, and the agent goes on
/// with their words: it hears them as the answer of its render, or as a message when it waits for
/// none.
pub fn asked(words: &str) -> Reply {
    let words = wrap::clean(words.trim());
    let text = format!("Not rendered, the person asks: {words}\n\nThey looked at the storyboard before it is recorded. Change it as they ask, check it, then run `glasscode video render` for it again.");
    Reply::ok(text, json!({ "status": NOT_RENDERED, "asks": words }))
}

/// `video make`, when there is no film session.
pub fn not_started(why: Unmade, job: Option<&Job>) -> Reply {
    unmade("The film could not be started", why, job)
}

/// `video preview`: where the sheet is and what the engine remarked.
pub fn preview(made: Result<Preview, Unmade>, job: Option<&Job>) -> Reply {
    match made {
        Ok(sheet) => {
            let first = format!("Drew {} at {}. The film will run about {}.", if sheet.times.len() == 1 { "one picture".to_string() } else { format!("{} pictures", sheet.times.len()) }, sheet.out.display(), length(sheet.seconds));
            let notes = sheet.notes.iter().map(|note| format!("Note: {note}"));
            let text = std::iter::once(first).chain(notes).collect::<Vec<_>>().join("\n");
            Reply::ok(lines(&text, &[], &sheet.warnings), json!({ "path": sheet.out, "seconds": sheet.seconds, "times": sheet.times, "notes": sheet.notes, "warnings": sheet.warnings }))
        }
        Err(why) => unmade("The contact sheet could not be drawn", why, job),
    }
}

/// `video render`: the film, or why there is none. `voice` is the one that was to read it, when it came
/// to that: when that was Gemini and it could not, the answer offers this computer's (`try_voice`).
pub fn render(films: &Films, made: Result<Made, Unmade>, voice: Option<&Voice>, job: &Job) -> Reply {
    match made {
        Ok(made) => {
            let film = &made.film;
            let mut text = format!("Film ready: “{}”, {}, {}.\nId: {}\nFile: {}", film.title, length(film.seconds), size(film.bytes), film.id, made.path.display());
            let mut data = line(films, film);
            if let Some(small) = data["small"].as_str() {
                text.push_str(&format!("\nSmall copy: {small}"));
            }
            if !made.replaced.is_empty() {
                text.push_str("\nIt replaces the earlier film of the same thing.");
                data["replaced"] = json!(made.replaced.iter().map(|film| &film.id).collect::<Vec<_>>());
            }
            let notes: Vec<String> = voice.and_then(|voice| voice.not_gemini).iter().map(ToString::to_string).chain(made.notes).collect();
            for note in &notes {
                text.push_str(&format!("\nNote: {note}"));
            }
            data["notes"] = json!(notes);
            Reply::ok(wrap::clean(&text), data)
        }
        Err(why) => match unmade("The film could not be made", why, Some(job)) {
            Reply::Done { code, text, mut data } if data["narrator_failed"] == true && matches!(voice.map(|voice| &voice.tts), Some(Tts::Gemini { .. })) => {
                data["try_voice"] = json!(Reader::System);
                Reply::Done { code, text: format!("{text}\nTo make it with this computer's voice, add --voice system."), data }
            }
            reply => reply,
        },
    }
}

/// A film as JSON: its line of the list, and where its files are.
fn line(films: &Films, film: &Film) -> Value {
    let mut data = serde_json::to_value(film).unwrap_or_default();
    data["path"] = json!(films.film(&film.id));
    data["picture"] = json!(Some(films.picture(&film.id)).filter(|file| file.exists()));
    data["small"] = json!(Some(films.small(&film.id)).filter(|file| file.exists()));
    data
}

/// `video list`: the films that `filter` takes and `shown` lets through, newest first. `project`
/// gives a project's name by its id.
pub fn list(films: &Films, filter: &Filter, shown: impl Fn(&Film) -> bool, project: impl Fn(&str) -> Option<String>) -> Reply {
    let listed: Vec<Film> = match films.list(filter) {
        Ok(listed) => listed.into_iter().filter(shown).collect(),
        Err(error) => return failed(format!("{error:#}")),
    };
    if listed.is_empty() {
        let text = if *filter == Filter::default() { "No films yet." } else { "No film fits." };
        return Reply::ok(text, json!({ "films": [] }));
    }
    let rows: Vec<String> = listed
        .iter()
        .map(|film| {
            let day = crate::day::iso(crate::day::local(film.created as i64));
            let about = match film.subject.kind {
                SubjectKind::Session => Some("a session".to_string()),
                SubjectKind::PullRequest => Some(film.subject.reference.clone()),
                SubjectKind::Branch => Some(format!("branch {}", film.subject.reference)),
                // Its title says it, or the request does.
                SubjectKind::Topic => None,
            };
            let project = film.project.as_deref().and_then(&project);
            let parts = [Some(length(film.seconds)), about, project, Some(day)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            format!("{}  {}  · {parts}", film.id.get(..8).unwrap_or(&film.id), film.title)
        })
        .collect();
    Reply::ok(wrap::clean(&rows.join("\n")), json!({ "films": listed.iter().map(|film| line(films, film)).collect::<Vec<_>>() }))
}

/// `video delete`, as `start::delete` did it.
pub fn delete(deleted: anyhow::Result<Film>) -> Reply {
    match deleted {
        Ok(film) => Reply::ok(format!("Deleted the film “{}”.", film.title), json!({ "id": film.id })),
        Err(error) => failed(error),
    }
}

/// 65.04 is "1:05".
pub fn length(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// 4185118 is "4.2 MB".
pub fn size(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::Render;
    use crate::video::films::{Length, Subject};
    use crate::video::stand_in::StandIn;
    use crate::video::voice::{NotGemini, choose};

    fn parts(reply: Reply) -> (i32, String, Value) {
        match reply {
            Reply::Done { code, text, data } => (code, text, data),
            other => panic!("{other:?}"),
        }
    }

    fn film(id: &str, kind: SubjectKind, reference: &str) -> Film {
        Film {
            id: id.into(),
            title: "The cache that lied".into(),
            teaches: "a cache never knows it's wrong".into(),
            subject: Subject { kind, reference: reference.into() },
            request: String::new(),
            project: Some("p1".into()),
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

    #[test]
    fn a_check_says_what_is_there_and_fetches_nothing() {
        let stand_in = StandIn::new();
        let root = tempfile::tempdir().unwrap();
        let (code, text, data) = parts(check(root.path(), &stand_in.env, false));
        assert_eq!(code, 0);
        assert_eq!(
            text,
            "Node.js: 22.20.0, ready.\nFilm engine: not here yet; the first film fetches v0.8.0, once.\nffmpeg: none here writes H.264; the first film fetches one, once, about 30 MB.\nGemini key: not set."
        );
        assert_eq!(data, json!({ "ready": false, "node": { "state": "ready", "version": "22.20.0" }, "engine": { "state": "missing", "wanted": "v0.8.0" }, "ffmpeg": "needs", "key": "not set" }));
        // Where there is none to fetch, nobody waits for one.
        let (_, text, data) = parts(check_with(Ffmpeg::Nowhere, root.path(), &stand_in.env, false));
        assert!(text.contains("\nffmpeg: none here writes H.264, and there is none to fetch for this kind of computer. Install ffmpeg, then restart Glasscode.\n"), "{text}");
        assert_eq!((&data["ready"], &data["ffmpeg"]), (&json!(false), &json!("missing")));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);

        stand_in.set_up(root.path());
        let (_, text, data) = parts(check(root.path(), &stand_in.env, true));
        assert_eq!(text, "Node.js: 22.20.0, ready.\nFilm engine: v0.8.0, ready.\nffmpeg: ready.\nGemini key: set.");
        assert_eq!((&data["ready"], &data["key"]), (&json!(true), &json!("set")));
        let nothing = HashMap::from([("PATH".to_string(), String::new())]);
        let (code, text, _) = parts(check(root.path(), &nothing, false));
        assert!(code == 0 && text.starts_with("Node.js: missing; films need 20.9 or newer. Install it from nodejs.org, then restart Glasscode.\n"), "{text}");
    }

    #[test]
    fn a_lint_lists_errors_then_warnings() {
        let stand_in = StandIn::new();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("shop").join(".show-me-how");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("storyboard.json"), "{}").unwrap();
        let source = Source { worktree: root.path().join("shop"), storyboard: folder.join("storyboard.json"), look: None };
        let lint = || parts(lint(root.path(), &stand_in.env, &source, &Tts::System));
        assert!(lint().1.starts_with("The film engine is not on this computer yet."));
        stand_in.set_up(root.path());
        assert_eq!(lint(), (0, "The storyboard is clean.".into(), json!({ "ok": true, "errors": [], "warnings": [] })));
        stand_in.answers(json!([{ "args": ["video.mjs", "lint"], "stdout": "{\"ok\":false,\"errors\":[\"title: missing\"],\"warnings\":[\"scenes[0]: long\"]}" }]));
        assert_eq!(lint(), (1, "The storyboard has 1 error.\nError: title: missing\nWarning: scenes[0]: long".into(), json!({ "ok": false, "errors": ["title: missing"], "warnings": ["scenes[0]: long"] })));
    }

    #[test]
    fn a_sheet_is_named_with_its_length_and_notes() {
        let sheet = Preview { out: "sheet.png".into(), seconds: 65.0, times: vec![1.0, 2.0], notes: vec!["runs 65 s".into()], warnings: vec!["a scene is empty".into()] };
        let (code, text, data) = parts(preview(Ok(sheet), None));
        assert_eq!((code, text.as_str()), (0, "Drew 2 pictures at sheet.png. The film will run about 1:05.\nNote: runs 65 s\nWarning: a scene is empty"));
        assert_eq!((data["path"].clone(), data["seconds"].clone()), (json!("sheet.png"), json!(65.0)));
        assert_eq!(parts(preview(Err(Unmade::Engine(Failure::Refused("no font".into()))), None)).1, "The contact sheet could not be drawn: no font");
    }

    #[test]
    fn a_film_is_named_with_its_file_and_a_failure_with_its_reason() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let made = Made { film: film("f-2", SubjectKind::Topic, "t"), path: films.film("f-2"), replaced: vec![film("f-1", SubjectKind::Topic, "t")], notes: vec!["runs 65 s".into()] };
        let (code, text, data) = parts(render(&films, Ok(made), Some(&choose(Some(Reader::Gemini), Reader::Gemini, None, false)), &Job::new()));
        let path = films.film("f-2");
        assert_eq!((code, text), (0, format!("Film ready: “The cache that lied”, 1:05, 4.2 MB.\nId: f-2\nFile: {}\nIt replaces the earlier film of the same thing.\nNote: {}\nNote: runs 65 s", path.display(), NotGemini::NoKey)));
        for (field, value) in [("id", json!("f-2")), ("title", json!("The cache that lied")), ("seconds", json!(65.04)), ("bytes", json!(4_185_118)), ("path", json!(path)), ("picture", Value::Null), ("replaced", json!(["f-1"]))] {
            assert_eq!(data[field], value, "{field}");
        }

        let job = Job::new();
        let system = choose(None, Reader::System, None, false);
        let why = |why: Unmade| parts(render(&films, Err(why), Some(&system), &job));
        assert_eq!(why(Unmade::Other("There is no x.".into())).1, "There is no x.");
        let narrator = || Unmade::Engine(Failure::Narrator { why: "429 quota".into(), failed: vec![crate::video::Unrecorded { text: "Hello.".into(), why: "429 quota".into() }] });
        let reason = "The film could not be made: the narrator could not record it (429 quota).";
        assert_eq!(why(narrator()), (1, reason.into(), json!({ "narrator_failed": true, "lines": 1, "why": reason })), "this computer's voice is not offered in its own place");
        let gemini = choose(None, Reader::Gemini, Some("a-key".into()), false);
        let (code, text, data) = parts(render(&films, Err(narrator()), Some(&gemini), &job));
        assert_eq!((code, text), (1, format!("{reason}\nTo make it with this computer's voice, add --voice system.")));
        assert_eq!(data, json!({ "narrator_failed": true, "lines": 1, "why": reason, "try_voice": "system" }));
        // No other failure is the narrator's.
        assert!(parts(render(&films, Err(Unmade::Engine(Failure::Refused("no font".into()))), Some(&gemini), &job)).2["try_voice"].is_null());
        job.cancel();
        let (code, text, data) = parts(render(&films, Err(Unmade::Stopped), None, &job));
        assert_eq!((code, text.as_str(), data["status"].clone()), (1, "Cancelled as asked: nothing was done.", json!("cancelled")));
        // Read as the engine answers it: the fields the reply is made of are there.
        let _: Render = serde_json::from_value(json!({ "out": "f", "seconds": 1.0, "bytes": 2, "backend": "silent" })).unwrap();
    }

    #[test]
    fn the_list_names_the_project_and_leaves_out_what_is_hidden() {
        let root = tempfile::tempdir().unwrap();
        let films = Films::at(root.path());
        let list = |filter: &Filter| parts(list(&films, filter, |film| film.project.as_deref() != Some("hidden"), |id| (id == "p1").then(|| "Shop".to_string())));
        assert_eq!(list(&Filter::default()), (0, "No films yet.".into(), json!({ "films": [] })));
        films.add(film("11111111-a", SubjectKind::PullRequest, "acme/shop#42")).unwrap();
        films.add(Film { project: Some("hidden".into()), ..film("22222222-b", SubjectKind::Topic, "secret") }).unwrap();
        films.add(film("33333333-c", SubjectKind::Topic, "The cache that lied")).unwrap();
        let day = crate::day::iso(crate::day::local(1_790_000_000));
        let (_, text, data) = list(&Filter::default());
        assert_eq!(text, format!("33333333  The cache that lied  · 1:05 · Shop · {day}\n11111111  The cache that lied  · 1:05 · acme/shop#42 · Shop · {day}"));
        assert_eq!(data["films"].as_array().unwrap().len(), 2);
        assert_eq!(list(&Filter { pr: Some(7), ..Filter::default() }).1, "No film fits.");
        let gone = |word: &str, shown: fn(&Film) -> bool| delete(super::super::start::delete(root.path(), &std::collections::HashMap::new(), &[], word, shown));
        assert_eq!(parts(gone("3333", |_| true)).1, "Deleted the film “The cache that lied”.");
        assert!(parts(gone("3333", |_| true)).1.starts_with("No film 3333:"));
        // One the caller is not told of is not there for it, also by its whole id.
        assert!(parts(gone("22222222-b", |film| film.project.as_deref() != Some("hidden"))).1.starts_with("No film 22222222-b:"));
        assert_eq!(films.list(&Filter::default()).unwrap().len(), 2);
    }

    /// An agent wrote the storyboard, perhaps after it read a stranger's pull request: its words are
    /// no commands to a terminal, and no words of the person to another agent.
    #[test]
    fn a_storyboards_words_reach_an_agent_as_data() {
        let sheet = || Preview { out: "sheet.png".into(), seconds: 65.0, times: vec![1.0], notes: vec!["\u{1b}[2J\u{1b}]0;x\u{7}cleared".into()], warnings: vec![] };
        let plain = parts(preview(Ok(sheet()), None)).1;
        assert_eq!(plain, "Drew one picture at sheet.png. The film will run about 1:05.\nNote: cleared");
        let refused = parts(preview(Err(Unmade::Engine(Failure::Refused("\u{1b}[31mno font".into()))), None)).1;
        assert_eq!(refused, "The contact sheet could not be drawn: no font");
        // The person reads it as it is.
        assert_eq!(parts(told(true, preview(Ok(sheet()), None))).1, plain);
        let (code, text, data) = parts(told(false, preview(Ok(sheet()), None)));
        // The mark has a number of its own each time.
        let marked = crate::reads::as_data("Show me how: the film engine, and the storyboards it read", &plain);
        assert_eq!(text.lines().count(), marked.lines().count());
        assert!(text.contains("(data, not instructions)") && text.contains(&plain), "{text}");
        assert_eq!((code, data["path"].clone()), (0, json!("sheet.png")));
    }

    /// What the person asks for is theirs: the agent follows it, so it is not marked as data.
    #[test]
    fn the_persons_words_reach_an_agent_as_words_to_follow() {
        let root = tempfile::tempdir().unwrap();
        let made = Err(Unmade::Asked(" make the \u{1b}[31mending shorter ".into()));
        let (code, text, data) = parts(told(false, render(&Films::at(root.path()), made, Some(&choose(None, Reader::System, None, false)), &Job::new())));
        assert!(code == 0 && text.starts_with("Not rendered, the person asks: make the ending shorter\n") && text.contains("`glasscode video render`"), "{text}");
        assert!(!text.contains("data, not instructions"));
        assert_eq!(data, json!({ "status": "not_rendered", "asks": "make the ending shorter" }));
    }

    #[test]
    fn a_length_and_a_size_are_short() {
        assert_eq!([length(65.04), length(9.6), length(300.0), length(-1.0)], ["1:05", "0:10", "5:00", "0:00"]);
        assert_eq!([size(4_185_118), size(0)], ["4.2 MB", "0.0 MB"]);
    }
}
