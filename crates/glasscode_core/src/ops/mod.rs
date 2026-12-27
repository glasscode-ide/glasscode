//! The registry of ops (design section 8): one table of everything Glasscode can be asked to do,
//! from the `glasscode` command, the manager's typed tools (M34) or the app itself (M33.1).
//!
//! An entry ([`OpSpec`]) names the op, its words on the command line and their other words, its
//! arguments and where each is on the line, what kind of effect it has, where it can run and the
//! frozen v1 kind. [`parse`] turns the command's words into an [`Op`] with no IO; [`json_schema`]
//! describes an op's arguments for MCP. The app's handlers are keyed by op name (`ops_run.rs` in
//! the app); [`targets`] says what an op touches, from ids, for the gate (M21).

pub mod core_reads;
mod help;
pub mod job;
mod parse;
mod schema;
mod spec;
mod table_app;
mod table_approvals;
mod table_board;
mod table_data;
mod table_device;
mod table_movein;
mod table_browser;
mod table_work;
mod table_forge;
mod table_journal;
mod table_playbooks;
mod table_manager;
mod table_memory;
mod table_project;
mod table_reads;
mod table_read;
mod table_session;
mod table_session_ext;
mod table_switch;
mod table_ui;
mod table_video;
mod table_words;
mod undo;
mod world;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::control::code;
use crate::paths::ProjectKey;

pub use help::help;
pub use undo::undo_of;
pub use parse::{ParseCtx, SessionView, find_session, name_of, parse};
pub use schema::{description, json_schema, typed};
pub use spec::{ArgKind, ArgSpec, At, EffectClass, Noun, OpGroup, OpHost, OpSpec, Options, Retry, Undo};
pub use world::{ProjectView, SessionPlace, World, WorktreeView, find_project, find_task, find_worktree, project_for, targets};

const TABLES: &[&[OpSpec]] = &[table_read::OPS, table_board::OPS, table_words::OPS, table_session::OPS, table_forge::OPS, table_project::OPS, table_app::OPS, table_manager::OPS, table_switch::OPS, table_ui::OPS, table_session_ext::OPS, table_reads::OPS, table_journal::OPS, table_approvals::OPS, table_memory::OPS, table_browser::OPS, table_playbooks::OPS, table_work::OPS, table_data::OPS, table_movein::OPS, table_device::OPS, table_video::OPS];
const NOUN_TABLES: &[&[Noun]] = &[table_read::NOUNS, table_board::NOUNS, table_words::NOUNS, table_switch::NOUNS, table_ui::NOUNS, table_reads::NOUNS, table_journal::NOUNS, table_approvals::NOUNS, table_memory::NOUNS, table_browser::NOUNS, table_playbooks::NOUNS, table_work::NOUNS, table_data::NOUNS, table_movein::NOUNS, table_device::NOUNS, table_video::NOUNS];

const ALL_OPS: [OpSpec; count(TABLES)] = flatten(TABLES, OpSpec::READ);
const ALL_NOUNS: [Noun; count(NOUN_TABLES)] = flatten(NOUN_TABLES, Noun { path: &[], also: &[], unknown: "" });

/// Every op, from every table.
pub static OPS: &[OpSpec] = &ALL_OPS;

/// Every noun of the command line with its other words (`session`: `sessions`, `s`).
pub static NOUNS: &[Noun] = &ALL_NOUNS;

const fn count<T>(tables: &[&[T]]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < tables.len() {
        n += tables[i].len();
        i += 1;
    }
    n
}

/// The tables one after the other, at compile time: each table file keeps its own list.
const fn flatten<T: Copy, const N: usize>(tables: &[&[T]], fill: T) -> [T; N] {
    let mut out = [fill; N];
    let (mut t, mut at) = (0, 0);
    while t < tables.len() {
        let mut i = 0;
        while i < tables[t].len() {
            out[at] = tables[t][i];
            at += 1;
            i += 1;
        }
        t += 1;
    }
    out
}

/// A v1 command whose v2 op has another name (exec-8). Sessions keep the words they were taught
/// (the first `cli::SKILL` and `CODEX_INSTRUCTIONS`, before M56) for as long as they live, and glasscoded, the glasses
/// and the voice worker call the same words, so the v1 words stay, with the same `--json`, until
/// the release that deletes v1 (M56): the slice that adds the v2 op makes the v1 words parse to it.
#[derive(Clone, Copy, Debug)]
pub struct Renamed {
    /// The v1 op, whose words stay.
    pub v1: &'static str,
    /// The op it becomes, and for whom.
    pub v2: &'static str,
    /// The slice that adds the v2 op.
    pub by: &'static str,
}

pub const RENAMED: &[Renamed] = &[
    // `glasscode log` (agent-log.jsonl) parses to `journal.query` of the actions with the v2
    // engine since M14: `table_journal::V2_WORDS`.
];

/// The v2 op a v1 op's words parse to with the v2 engine, and the arguments it then gets.
pub(crate) fn v2_words(v1: &str) -> Option<(&'static OpSpec, &'static [(&'static str, &'static str)])> {
    let (_, v2, args) = table_journal::V2_WORDS.iter().find(|(name, _, _)| *name == v1)?;
    Some((find(v2)?, *args))
}

/// The entry of an op, by its name.
pub fn find(name: &str) -> Option<&'static OpSpec> {
    OPS.iter().find(|op| op.name == name)
}

/// An op with its arguments: what `parse` makes of a command line, and what the typed tools
/// send. In JSON: `{"op": "board.done", "args": {"task": "zysg"}}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub spec: &'static OpSpec,
    pub args: Value,
}

impl Op {
    pub fn name(&self) -> &'static str {
        self.spec.name
    }

    /// A text or word argument, as given; None when it is left out.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.args.get(name).and_then(Value::as_str)
    }

    /// A switch: on, or left out.
    pub fn on(&self, name: &str) -> bool {
        self.args.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    /// A number argument (a count, a pull request, an id).
    pub fn number(&self, name: &str) -> Option<u64> {
        self.args.get(name).and_then(Value::as_u64)
    }

    /// An option given any number of times, in order.
    pub fn texts(&self, name: &str) -> Vec<String> {
        self.args.get(name).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    /// A dry run (ops-22, the v2 engine's `--dry-run`): say what it would do, and do nothing.
    pub fn dry_run(&self) -> bool {
        self.spec.dry_runs() && self.on("dry_run")
    }

    /// A day: None when left out, `Some(None)` for "no day", else the day.
    pub fn day(&self, name: &str) -> Option<Option<crate::day::Day>> {
        match self.args.get(name)? {
            Value::Null => Some(None),
            value => Some(value.as_str().and_then(crate::day::parse_iso)),
        }
    }
}

impl Serialize for Op {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shape<'a> {
            op: &'a str,
            args: &'a Value,
        }
        Shape { op: self.spec.name, args: &self.args }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Op {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Op, D::Error> {
        #[derive(Deserialize)]
        struct Shape {
            op: String,
            #[serde(default)]
            args: Value,
        }
        let shape = Shape::deserialize(deserializer)?;
        let spec = find(&shape.op).ok_or_else(|| serde::de::Error::custom(format!("no op “{}”", shape.op)))?;
        let args = if shape.args.is_null() { Value::Object(Default::default()) } else { shape.args };
        Ok(Op { spec, args })
    }
}

/// What an op touches, resolved by Rust from ids (M12.2), for the gate (M21).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Targets {
    pub projects: Vec<ProjectKey>,
    pub sessions: Vec<String>,
    pub repos: Vec<String>,
    pub paths: Vec<PathBuf>,
    pub leaves_machine: bool,
}

/// What a reply to an op leaves for the journal (ops-21): the op, its arguments and what it
/// touched, who asked, what was decided and how it ended, as fields rather than a sentence. The
/// app makes one for each reply of the `glasscode` command; M14 writes them as `op.*` events, and
/// Activity's sentence is made from them there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub op: String,
    pub args: Value,
    pub targets: Targets,
    pub effect: EffectClass,
    /// The op that takes it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
    /// Who asked: "you", "session", "manager" or "outside".
    pub caller: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub decision: Decided,
    /// Its reply's exit code (`control::code`).
    pub code: i32,
    pub at_ms: u64,
}

/// How an op came to run, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decided {
    /// A rule let it run.
    Allowed,
    /// It waited, and the person allowed it.
    Approved,
    /// The person said no.
    Denied,
    /// A rule never lets it run.
    Never,
}

impl Action {
    pub fn of(op: &Op, targets: Targets, caller: &str, session: Option<String>, decision: Decided, code: i32, at_ms: u64) -> Action {
        let undo = match op.spec.undo {
            Undo::Inverse(other) => Some(other.to_string()),
            Undo::None => None,
        };
        Action { op: op.name().to_string(), args: op.args.clone(), targets, effect: op.spec.effect, undo, caller: caller.to_string(), session, decision, code, at_ms }
    }
}

/// An op's answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpReply {
    Done { text: String, data: Value },
    /// The person has to allow it first.
    Waiting { pending: String, summary: String },
    Failed(OpError),
}

/// What went wrong: a class, and words for the caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpError {
    #[serde(flatten)]
    pub code: ErrorCode,
    pub text: String,
}

/// What `parse` gives for words that are not an op it can take.
pub type ParseError = OpError;

/// The class of an error. Each maps to an exit code of the `glasscode` command
/// ([`ErrorCode::exit_code`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ErrorCode {
    /// It did not work (exit 1).
    Failed,
    /// The words are not right (exit 2).
    Usage,
    /// What they name is not there (exit 1, as "failed" always was).
    NotFound,
    /// What they name could be several things (exit 2), up to six of them.
    Ambiguous { candidates: Vec<Candidate> },
    /// Not allowed: the person said no, or the settings (exit 5).
    Denied,
    /// Its host is not here (exit 3); `queued` when it runs once the host is back.
    Unavailable { host: OpHost, queued: bool },
    /// The prompt an answer names is not the one on the screen now (exit 1): nothing was sent.
    StalePrompt,
    /// Only the person may do this (exit 5): the manager says so and shows them where.
    NeedsPerson,
    /// The same call (its op id) is still running, or was made with other arguments (exit 1):
    /// ask again once it answered, or use a new op id.
    Busy,
}

impl ErrorCode {
    pub fn exit_code(&self) -> i32 {
        match self {
            ErrorCode::Failed | ErrorCode::NotFound | ErrorCode::StalePrompt | ErrorCode::Busy => code::FAILED,
            ErrorCode::Usage | ErrorCode::Ambiguous { .. } => code::USAGE,
            ErrorCode::Unavailable { .. } => code::NOT_RUNNING,
            ErrorCode::Denied | ErrorCode::NeedsPerson => code::DENIED,
        }
    }
}

/// One of the things an ambiguous word could mean.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

impl OpError {
    pub fn new(code: ErrorCode, text: impl Into<String>) -> OpError {
        OpError { code, text: text.into() }
    }

    pub fn usage(text: impl Into<String>) -> OpError {
        OpError::new(ErrorCode::Usage, text)
    }

    pub fn exit_code(&self) -> i32 {
        self.code.exit_code()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Kind;

    /// `cli.rs` as written, with every run of white space made one space.
    fn help_text() -> String {
        squeeze(&help(None))
    }

    fn squeeze(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The words that name an op: its own, and every other word for each.
    fn spellings(op: &OpSpec) -> Vec<Vec<String>> {
        let mut out: Vec<Vec<String>> = vec![Vec::new()];
        for (i, word) in op.cli.iter().enumerate() {
            let last = i + 1 == op.cli.len();
            let path = &op.cli[..i + 1];
            let mut words: Vec<&str> = vec![word];
            if last {
                words.extend(op.aliases.iter().filter(|a| !a.is_empty() && **a != "*"));
            } else {
                words.extend(NOUNS.iter().find(|n| n.path == path).map(|n| n.also).unwrap_or_default());
            }
            out = out.iter().flat_map(|prefix| words.iter().map(move |w| [prefix.clone(), vec![w.to_string()]].concat())).collect();
        }
        out
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = OPS.iter().map(|op| op.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "an op name is used twice");
        // No two ops answer to the same words, and no op to the words of a command still to come.
        let mut seen: std::collections::HashMap<Vec<String>, &str> = std::collections::HashMap::new();
        for op in OPS {
            assert!(!op.cli.is_empty() && op.name.split('.').count() >= 2, "{}", op.name);
            for words in spellings(op) {
                if let Some(other) = seen.insert(words.clone(), op.name) {
                    panic!("{words:?} names both {other} and {}", op.name);
                }
            }
            // One op per place takes "no word" or "any word".
            for special in ["", "*"] {
                let twins = OPS.iter().filter(|o| o.cli.len() == op.cli.len() && o.cli[..o.cli.len() - 1] == op.cli[..op.cli.len() - 1] && o.aliases.contains(&special)).count();
                assert!(twins <= 1, "two ops after {:?} take {special:?}", &op.cli[..op.cli.len() - 1]);
            }
            let mut fields: Vec<&str> = op.args.iter().map(|a| a.name).collect();
            fields.sort_unstable();
            let n = fields.len();
            fields.dedup();
            assert_eq!(fields.len(), n, "{} has an argument twice", op.name);
            // An option belongs to one argument that takes its value; a switch may read it as well.
            let mut flags: Vec<&str> = op.args.iter().filter(|a| a.kind != ArgKind::Switch).flat_map(|a| a.at.flags().iter().copied()).collect();
            flags.sort_unstable();
            let n = flags.len();
            flags.dedup();
            assert_eq!(flags.len(), n, "{} has an option twice", op.name);
        }
    }

    #[test]
    fn every_spec_has_example() {
        for op in OPS {
            assert!(!op.examples.is_empty(), "{} has no example", op.name);
            assert!(!op.summary.is_empty(), "{} has no summary", op.name);
            for arg in op.args {
                assert!(!arg.help.is_empty(), "{}: {} has no help", op.name, arg.name);
                assert_eq!(arg.required, !arg.missing.is_empty(), "{}: {} is required exactly when it says what is missing", op.name, arg.name);
                assert!(!(arg.required && arg.default.is_some()), "{}: {} is required and has a default", op.name, arg.name);
                assert!(matches!(arg.at, At::Word(_) | At::Rest(_)) || !arg.at.flags().is_empty(), "{}: {} has no place", op.name, arg.name);
            }
        }
    }

    /// The commands HELP documents without a line of their own (and the v2 engine's, which HELP
    /// does not list until it is generated, M33.1), and those whose line says only how to call
    /// them or whose words there are no summary: their summary (and for the first, their
    /// example) are written here.
    const UNDOCUMENTED: &[&str] = &["board.undo", "board.unsnooze", "words.recent", "manager.forget", "switch.units", "switch.check", "switch.move", "worktree.move", "worktree.owner", "journal.events", "journal.query", "approvals.list", "approvals.decide", "session.report", "browser.read", "browser.act", "browser.eval", "playbook.check", "playbook.test", "work.list", "work.show", "work.done", "work.drop", "work.reopen", "ops.cancel", "ops.undo"];
    const NO_DESCRIPTION: &[&str] = &[
        "board.show",
        "board.edit",
        "session.list",
        "project.list",
        "worktree.list",
        "manager.follow_up.list",
        "manager.check.list",
        "app.open",
        "app.notify",
        "session.rename",
        "session.close",
        "session.restart",
        "session.hand_off",
        "session.move",
        "pr.label",
        "project.import",
        "project.set_account",
        "worktree.new",
        "worktree.rename",
        "worktree.remove",
        "ticket.start",
        "ticket.move",
        "ticket.comment",
        "manager.show",
        "manager.follow_up.add",
        "manager.follow_up.done",
        "manager.follow_up.drop",
        "manager.message.draft",
        "manager.message.approve",
        "manager.message.reject",
        "manager.check.add",
        "manager.check.remove",
        "manager.budget",
    ];

    #[test]
    fn summaries_and_examples_are_helps_own_words() {
        let help = help_text();
        // The v2 engine's are not in v1's help (rule 2).
        for op in OPS.iter().filter(|op| !UNDOCUMENTED.contains(&op.name) && !op.v2_only) {
            for example in op.examples {
                assert!(help.contains(&squeeze(example)), "{}: “{example}” is not in HELP", op.name);
            }
            if !NO_DESCRIPTION.contains(&op.name) {
                assert!(help.contains(&squeeze(op.summary)), "{}: “{}” is not in HELP", op.name, op.summary);
            }
        }
    }

    /// Each command line of the help is an op's example, and every op the help documents is in it.
    #[test]
    fn every_help_line_is_an_op() {
        let printed = help(None);
        let lines: Vec<&str> = printed.lines().filter(|l| l.starts_with("  ") && l[2..].starts_with(|c: char| c.is_ascii_lowercase())).collect();
        assert!(lines.len() > 60, "{}", lines.len());
        let examples: Vec<String> = OPS.iter().flat_map(|op| op.examples.iter().map(|e| squeeze(e))).collect();
        for line in lines {
            let line = squeeze(line);
            assert!(examples.iter().any(|e| line.starts_with(e.as_str())), "“{line}” is no op's example");
        }
        let placed: Vec<&str> = help::SECTIONS.iter().flat_map(|s| s.lines.iter().filter_map(help::Line::op)).collect();
        for op in OPS.iter().filter(|op| !op.v2_only && !UNDOCUMENTED.contains(&op.name)) {
            assert!(placed.contains(&op.name) || op.examples.iter().any(|e| printed.contains(e)), "{} is not in the help", op.name);
        }
    }

    /// The ops v1 counts as reads (they run for anyone Settings › Permissions lets read) that are not
    /// reads in v2: asking the manager changes nothing by itself, but it is input to its agent.
    const V1_READS: &[&str] = &["manager.ask"];

    #[test]
    fn kinds_and_effects_agree() {
        for op in OPS {
            if op.effect == EffectClass::Read {
                assert_eq!(op.kind_v1, Kind::Read, "{}", op.name);
            }
            assert_eq!(op.kind_v1 == Kind::Read && op.effect != EffectClass::Read, V1_READS.contains(&op.name), "{}", op.name);
            assert_eq!(op.effect == EffectClass::Read, matches!(op.group, OpGroup::Read | OpGroup::ForgeRead), "{}", op.name);
            // What the v2 engine adds (the server-sync plan's switch, M33.2's ops, M21.2's approvals) is never one of
            // v1's commands under another name: v1 does not know its words (a parse test).
            if op.v2_only {
                assert!(["switch.", "worktree.", "ui.", "session.", "pr.", "review.", "ci.", "git.", "file.", "usage.", "settings.", "journal.", "approvals.", "memory.", "browser.", "playbook.", "work.", "ops.", "manager.wake", "manager.stop", "manager.feedback", "policy.", "schedule.", "data.", "movein.", "device.", "video."].iter().any(|p| op.name.starts_with(p)), "{}", op.name);
            }

            if let Undo::Inverse(other) = op.undo {
                let inverse = find(other).unwrap_or_else(|| panic!("{}: no op {other}", op.name));
                assert_ne!(inverse.effect, EffectClass::Read, "{}", op.name);
            }
        }
    }

    /// What each op is, in one line: so that a change to a group, effect, retry class, host, v1 kind or
    /// undo is one a review sees (name, group, effect, retry, host, v1 kind, undo, person only, and
    /// "v2" for an op only the v2 engine knows).
    #[test]
    fn the_table_in_short() {
        let short: Vec<String> = OPS
            .iter()
            .map(|op| {
                let undo = match op.undo {
                    Undo::None => "-",
                    Undo::Inverse(other) => other,
                };
                let line = format!("{} {:?} {:?} {:?} {:?} {} {undo} {}", op.name, op.group, op.effect, op.retry, op.host, op.kind_v1.key(), if op.human_only { "person" } else { "-" });
                if op.v2_only { format!("{line} v2") } else { line }
            })
            .collect();
        let pinned = "
        session.list Read Read Idempotent SessionHost read - -
        session.show Read Read Idempotent SessionHost read - -
        session.read Read Read Idempotent SessionHost read - -
        pr.status ForgeRead Read Idempotent Network read - -
        pr.list ForgeRead Read Idempotent Network read - -
        project.list Read Read Idempotent Core read - -
        worktree.list Read Read Idempotent Core read - -
        account.list Read Read Idempotent Core read - -
        ticket.list Read Read Idempotent Network read - -
        ticket.show Read Read Idempotent Network read - -
        app.status Read Read Idempotent Window read - -
        app.log Read Read Idempotent Core read - -
        app.approvals Read Read Idempotent Window read - -
        app.whoami Read Read Idempotent Core read - -
        manager.status Read Read Idempotent Core read - -
        manager.brief Read Read Idempotent Core read - -
        manager.memory Read Read Idempotent Core read - -
        manager.follow_up.list Read Read Idempotent Core read - -
        manager.message.list Read Read Idempotent Core read - -
        manager.check.list Read Read Idempotent Core read - -
        board.list Read Read Idempotent Core read - -
        board.show Read Read Idempotent Core read - -
        board.add Board LocalWrite AtMostOnce Core board board.remove -
        board.done Board LocalWrite Idempotent Core board board.undo -
        board.undo Board LocalWrite Idempotent Core board board.done -
        board.snooze Board LocalWrite Idempotent Core board board.unsnooze -
        board.unsnooze Board LocalWrite Idempotent Core board - -
        board.pin Board LocalWrite Idempotent Core board board.unpin -
        board.unpin Board LocalWrite Idempotent Core board board.pin -
        board.move Board LocalWrite Idempotent Core board - -
        board.note Board LocalWrite AtMostOnce Core board - -
        board.edit Board LocalWrite Idempotent Core board - -
        board.remove Board Destructive Idempotent Core board - -
        board.recurring Read Read Idempotent Core read - -
        words.recent Read Read Idempotent Core read - person
        session.child SessionStart Create AtMostOnce SessionHost start session.close - v2
        session.new SessionStart Create AtMostOnce SessionHost start session.close -
        session.open Navigate Navigate Idempotent Window show - -
        session.rename SessionControl LocalWrite Idempotent SessionHost rename session.rename -
        session.close SessionControl Destructive Idempotent SessionHost close - -
        session.restart SessionControl Destructive AtMostOnce SessionHost close - -
        session.send SessionInput SessionInput AtMostOnce SessionHost send - -
        session.hand_off SessionStart Create AtMostOnce SessionHost move - -
        session.move Worktree Create Verifiable SessionHost move session.move -
        pr.review SessionStart Create AtMostOnce SessionHost start session.close -
        pr.build SessionStart Create AtMostOnce SessionHost start session.close -
        pr.rerun ForgeWrite Outward AtMostOnce Network github - -
        pr.comment ForgeWrite Outward AtMostOnce Network github - -
        pr.label ForgeWrite Outward Idempotent Network github pr.label -
        pr.open_draft ForgeWrite Outward Verifiable SessionHost github - -
        pr.ready ForgeWrite Outward Verifiable SessionHost github - - v2
        ticket.start SessionStart Create AtMostOnce SessionHost start session.close -
        ticket.move Tickets Outward Idempotent Network tickets ticket.move -
        ticket.comment Tickets Outward AtMostOnce Network tickets - -
        project.import Project Create Verifiable SessionHost import project.remove -
        project.remove Project Destructive Idempotent SessionHost close - -
        project.set_account Settings LocalWrite Idempotent SessionHost settings project.set_account -
        worktree.new Worktree Create Verifiable SessionHost start worktree.remove -
        worktree.rename Worktree LocalWrite Verifiable SessionHost rename worktree.rename -
        worktree.remove Worktree Destructive Idempotent SessionHost remove - -
        worktree.clean Worktree Destructive Idempotent SessionHost remove - -
        worktree.open Navigate Navigate Idempotent Window show - -
        app.open Navigate Navigate Idempotent Window show - -
        app.notify Board LocalWrite AtMostOnce Window board - -
        app.wait Read Read Idempotent Window read - -
        ops.cancel Read Read Idempotent Window read - - v2
        ops.undo Read Read Idempotent Window read - - v2
        manager.wake Manager LocalWrite Idempotent Core board - - v2
        manager.stop Manager LocalWrite Idempotent Core board - person v2
        manager.feedback Manager LocalWrite Idempotent Core board - person v2
        manager.ask Manager SessionInput AtMostOnce Core read - -
        manager.say Navigate Navigate AtMostOnce Window show - -
        manager.tour Navigate Navigate Idempotent Window show - -
        manager.remember Memory LocalWrite AtMostOnce Core board manager.forget -
        manager.forget Memory Destructive Idempotent Core board - -
        manager.show Navigate Navigate Idempotent Window show - -
        manager.scene Navigate Navigate Idempotent Window show - -
        manager.voice_token Read Read Idempotent Window read - -
        manager.budget Settings LocalWrite Idempotent Core settings - person
        manager.follow_up.add Manager LocalWrite AtMostOnce Core board manager.follow_up.drop -
        manager.follow_up.done Manager LocalWrite Idempotent Core board - -
        manager.follow_up.drop Manager LocalWrite Idempotent Core board - -
        manager.message.draft Message LocalWrite AtMostOnce Core board manager.message.reject -
        manager.message.approve Message Outward AtMostOnce Core board - person
        manager.message.reject Message LocalWrite Idempotent Core board - person
        manager.check.add Manager LocalWrite AtMostOnce Core board manager.check.remove -
        manager.check.remove Manager Destructive Idempotent Core board - -
        switch.units Read Read Idempotent SessionHost read - - v2
        switch.check Read Read Idempotent SessionHost read - - v2
        switch.move Worktree Create Verifiable SessionHost move worktree.move - v2
        worktree.move Worktree Create Verifiable SessionHost move worktree.move - v2
        worktree.owner Read Read Idempotent Core read - - v2
        ui.state Read Read Idempotent Window read - - v2
        ui.open Navigate Navigate Idempotent Window show ui.open - v2
        ui.back Navigate Navigate Idempotent Window show ui.forward - v2
        ui.forward Navigate Navigate Idempotent Window show ui.back - v2
        ui.panel Navigate Navigate Idempotent Window show ui.panel - v2
        ui.point Navigate Navigate Idempotent Window show - - v2
        ui.say Navigate Navigate AtMostOnce Window show - - v2
        ui.tour Navigate Navigate Idempotent Window show - - v2
        ui.topic Navigate Navigate Idempotent Window show - - v2
        ui.scene Navigate Navigate Idempotent Window show - - v2
        session.answer SessionInput SessionInput AtMostOnce SessionHost send - - v2
        session.interrupt SessionControl SessionInput Idempotent SessionHost send - - v2
        session.keys SessionInput SessionInput AtMostOnce SessionHost send - - v2
        session.mode SessionControl LocalWrite Verifiable SessionHost send - - v2
        pr.view ForgeRead Read Idempotent Network read - - v2
        pr.checks ForgeRead Read Idempotent Network read - - v2
        pr.diff ForgeRead Read Idempotent Network read - - v2
        review.threads ForgeRead Read Idempotent Network read - - v2
        ci.log ForgeRead Read Idempotent Network read - - v2
        git.status Read Read Idempotent SessionHost read - - v2
        git.log Read Read Idempotent SessionHost read - - v2
        git.diff Read Read Idempotent SessionHost read - - v2
        file.read Read Read Idempotent SessionHost read - - v2
        usage.get Read Read Idempotent Window read - - v2
        settings.get Read Read Idempotent Core read - - v2
        settings.set Settings LocalWrite Idempotent Core settings settings.set - v2
        journal.events Read Read Idempotent Core read - - v2
        journal.query Read Read Idempotent Core read - - v2
        session.report Read Read Idempotent Core read - - v2
        approvals.list Read Read Idempotent Window read - person v2
        approvals.decide Settings LocalWrite Idempotent Window settings - person v2
        memory.search Read Read Idempotent Core read - - v2
        memory.show Read Read Idempotent Core read - - v2
        memory.brief Read Read Idempotent Core read - - v2
        memory.note Memory LocalWrite Idempotent Core board - - v2
        memory.propose Memory LocalWrite Idempotent Core board - - v2
        memory.accept Memory LocalWrite Idempotent Core board - person v2
        memory.reject Memory LocalWrite Idempotent Core board - person v2
        memory.merge Memory LocalWrite Idempotent Core board - - v2
        memory.let_go Memory LocalWrite Idempotent Core board - - v2
        memory.rewrite Memory LocalWrite Idempotent Core board - - v2
        memory.forget Memory Destructive Verifiable Core board - person v2
        memory.pending Read Read Idempotent Core read - person v2
        browser.read Read Read Idempotent Window read - - v2
        browser.act Browser Outward AtMostOnce Window board - - v2
        browser.eval Browser Outward AtMostOnce Window board - - v2
        playbook.check Read Read Idempotent Core read - - v2
        playbook.test Read Read Idempotent Core read - - v2
        playbook.set Settings LocalWrite Idempotent Core settings - person v2
        policy.set Settings LocalWrite Idempotent Core settings - person v2
        schedule.list Read Read Idempotent Core read - - v2
        schedule.add Manager LocalWrite AtMostOnce Core board schedule.remove - v2
        schedule.remove Manager Destructive Idempotent Core board - - v2
        schedule.set Settings LocalWrite Idempotent Core settings - person v2
        work.list Read Read Idempotent Core read - - v2
        work.show Read Read Idempotent Core read - - v2
        work.done Board LocalWrite Idempotent Core board work.reopen person v2
        work.drop Board LocalWrite Idempotent Core board work.reopen person v2
        work.reopen Board LocalWrite Idempotent Core board work.done person v2
        data.export Settings LocalWrite Verifiable Core settings - person v2
        data.schedule Settings LocalWrite Verifiable Core settings - person v2
        data.move_out Settings LocalWrite Verifiable Core settings - person v2
        data.import Settings LocalWrite Verifiable Core settings - person v2
        data.forget Settings Destructive Verifiable Core settings - person v2
        data.uninstall Settings Destructive Verifiable Core settings - person v2
        movein.open Manager LocalWrite Idempotent Window settings - person v2
        movein.read Manager LocalWrite Verifiable Window settings - person v2
        movein.accept Manager LocalWrite Idempotent Window settings - person v2
        movein.drop Manager LocalWrite Idempotent Window settings - person v2
        movein.undo Manager Destructive Verifiable Window settings - person v2
        movein.study Manager LocalWrite Verifiable Window settings - person v2
        movein.retry Manager LocalWrite Verifiable Window settings - person v2
        device.list Read Read Idempotent Window read - - v2
        device.open Navigate Navigate Idempotent Window show - - v2
        video.make SessionStart Create AtMostOnce Window start session.close - v2
        video.check Read Read Idempotent Window read - - v2
        video.guide Read Read Idempotent Window read - - v2
        video.lint Read Read Idempotent Window read - - v2
        video.preview Video LocalWrite Idempotent Window board - - v2
        video.render Video Create Verifiable Window board - - v2
        video.list Read Read Idempotent Window read - - v2
        video.open Video Navigate Idempotent Window show - - v2
        video.delete Video Destructive Verifiable Window remove - person v2
        ";
        let pinned: Vec<&str> = pinned.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        assert_eq!(short, pinned);
    }

    #[test]
    fn every_noun_has_its_words_and_every_op_its_noun() {
        for op in OPS {
            for depth in 1..op.cli.len() {
                assert!(NOUNS.iter().any(|n| n.path == &op.cli[..depth]), "{}: no noun {:?}", op.name, &op.cli[..depth]);
            }
        }
        for noun in NOUNS {
            assert!(OPS.iter().any(|op| op.cli.len() > noun.path.len() && op.cli[..noun.path.len()] == *noun.path), "noun {:?} has no op", noun.path);
        }
    }

    /// With the v2 engine a word no argument takes is an error, not dropped silently: `session new
    /// "fix it"` would start a session without its message. v1 reads them as it always did.
    #[test]
    fn a_stray_word_is_an_error_with_v2() {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let v2 = ParseCtx { v2: true, ..Default::default() };
        let stray = parse(&words(&["session", "new", "--project", "app", "Fix the typo"]), &v2).unwrap_err();
        assert!(stray.text.contains("“Fix the typo”: no argument of session new takes it"), "{}", stray.text);
        assert!(parse(&words(&["session", "new", "--project", "app", "--message", "Fix the typo"]), &v2).is_ok());
        assert!(parse(&words(&["session", "new", "--project", "app", "Fix the typo"]), &ParseCtx::default()).is_ok(), "v1 as before");
        // An op that takes the rest of the words takes them all.
        assert!(parse(&words(&["board", "add", "Ask", "Sam", "by", "Friday"]), &v2).is_ok());
    }

    /// The skill sessions were taught before M56 (`cli::SKILL` then), and Codex's instructions.
    const TAUGHT_BEFORE_M56: &str = r#"---
name: glasscode
description: Control Glasscode, the app this session runs in, with the `glasscode` command. Use it to read and update the person's Today board (their tasks, who asked what, deadlines), to start new sessions (for a pull request, a ticket, a review) in their own worktrees, to see other sessions, accounts, projects, tickets and pull requests, and to rename, clean up or remove worktrees.
---

# The `glasscode` command

This session runs inside Glasscode. `glasscode` controls the app the way the person does with
the mouse: run `glasscode help` (or `glasscode help board`) for every command.

- **Today board.** The person reads it every morning. When they ask you to remember something,
  note a promise, or track who asked for what, add it: `glasscode board add "Send Sam the
  wording for the sign-up page" --asked-by Sam --via Slack --due fri`. Waiting on someone:
  `--waiting-on Alex`. `glasscode board` shows the board; `board done <id>` ticks a task off.
  Put tasks here when the person asks you to remember or track something.
- **Other work in parallel.** To build a pull request or a ticket in its own session instead of
  this one: `glasscode pr build 958`, `glasscode ticket start ENG-42`, or
  `glasscode session new --project my-app --branch fix/retry --message "…"`. New sessions start
  in the background; tell the person what you started.
- **Looking around.** `glasscode session list`, `session read <session>`, `pr status 958`,
  `account list`, `worktree list`, `ticket show ENG-42`. Add `--json` to parse the answer.
- **Cleaning up.** `glasscode worktree clean --merged --dry-run` first, then without `--dry-run`.
- **The manager.** When the person has switched on their manager (the agent above all their
  sessions), leave it a note with `glasscode manager remember "…"` (a fact it should keep) or
  `glasscode manager follow-up add "…" --person Sam` (something it should keep an eye on).

Some commands (closing sessions, removing worktrees, messaging other sessions, moving tickets)
wait until the person allows them in Glasscode; the command says so and exits with code 4 if
they have not answered in time. Do not retry those in a loop: tell the person it waits for them,
and use `glasscode wait <id>` later. Exit code 5 means they said no or their settings do not
allow it; do not try another way around it.
"#;
    const TAUGHT_BEFORE_M56_CODEX: &str = "This session runs inside Glasscode, the app the person uses to run their agents. The `glasscode` command controls it (run `glasscode help`): the person's Today board (`glasscode board`, `glasscode board add \"…\" --asked-by Name --due fri` when they ask you to remember or track something), new sessions for other work (`glasscode pr build 958`, `glasscode ticket start ENG-42`, `glasscode session new …`), and the state of sessions, projects, worktrees, accounts, tickets and pull requests (`--json` to parse). When the person has switched on their manager (the agent above all their sessions), leave it a note with `glasscode manager remember \"…\"` (a fact it should keep) or `glasscode manager follow-up add \"…\"` (something it should keep an eye on). Commands that need the person's OK wait for them in Glasscode and exit with code 4 if they have not answered: tell the person and do not retry in a loop. Exit code 5 means not allowed.";

    /// The words every session was taught still name ops (exec-8): each `glasscode …` of the skill
    /// and of Codex's instructions parses, and so does every bare command in them.
    #[test]
    fn the_words_sessions_were_taught_still_parse() {
        let ctx = ParseCtx { caller_is_person: false, caller_session: Some("d740a312-2980-49ad-96b0-17b1bc7bcb50".into()), ..Default::default() };
        let mut seen = 0;
        // The words of today's skill and Codex's instructions, and those of the first manager's,
        // which sessions started before M56 still use.
        let v2 = ParseCtx { v2: true, ..ctx.clone() };
        for (text, ctx) in [(TAUGHT_BEFORE_M56, &v2), (TAUGHT_BEFORE_M56_CODEX, &v2), (crate::cli::SKILL_V2, &v2), (crate::cli::FILM_SKILL, &v2), (crate::cli::CODEX_INSTRUCTIONS_V2, &v2), (crate::video::guide::STEPS, &v2)] {
            let squeezed = squeeze(text);
            for (i, span) in squeezed.split('`').enumerate() {
                let line = span.trim_start_matches("glasscode ").trim();
                // Inside backticks, a command line; not `--json`, `help` (the command's own) or prose.
                if i % 2 == 0 || line.starts_with("--") || line.starts_with("help") || line == "glasscode" || !line.starts_with(|c: char| c.is_ascii_lowercase()) {
                    continue;
                }
                let line = line.replace("<session>", "this").replace("<id>", "7");
                let words = shell_words(&line);
                assert!(parse(&words, &ctx).is_ok(), "“{line}”: {:?}", parse(&words, &ctx));
                seen += 1;
            }
        }
        assert!(seen >= 15, "{seen}");
        // The ones that get another name in v2 are still v1's ops.
        for renamed in RENAMED {
            assert!(find(renamed.v1).is_some(), "{}", renamed.v1);
            let first = renamed.v2.split([' ', ',']).next().unwrap();
            assert!(find(first).is_none(), "{} exists now: make `{}`'s words parse to it, with the same --json, and drop it here ({})", first, renamed.v1, renamed.by);
        }
    }

    /// The memory commands v2 teaches sessions (M20.2) parse with the v2 engine.
    #[test]
    fn the_memory_words_sessions_are_taught_parse_in_v2() {
        let ctx = ParseCtx { caller_is_person: false, caller_session: Some("d740a312-2980-49ad-96b0-17b1bc7bcb50".into()), v2: true, ..Default::default() };
        let mut seen = 0;
        for text in [crate::cli::MEMORY_INSTRUCTIONS, crate::cli::MEMORY_BRIEF_ASK] {
            for (i, span) in squeeze(text).split('`').enumerate() {
                if i % 2 == 0 || !span.starts_with("glasscode memory") {
                    continue;
                }
                let words = shell_words(span.trim_start_matches("glasscode "));
                assert!(parse(&words, &ctx).is_ok(), "“{span}”: {:?}", parse(&words, &ctx));
                seen += 1;
            }
        }
        assert_eq!(seen, 4);
        let v1 = ParseCtx { v2: false, ..ctx };
        assert!(parse(&["memory".into(), "search".into(), "x".into()], &v1).is_err(), "unknown with v1, as before");
    }

    /// Words as a shell splits a simple line: spaces, and "…" as one word.
    fn shell_words(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut word = String::new();
        let mut quoted = false;
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                ' ' if !quoted => {
                    if !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                }
                c => word.push(c),
            }
        }
        if !word.is_empty() {
            out.push(word);
        }
        out
    }

    #[test]
    fn an_action_is_made_from_its_op() {
        let op = Op { spec: find("board.done").unwrap(), args: serde_json::json!({ "task": "zysg" }) };
        let action = Action::of(&op, Targets::default(), "session", Some("s1".into()), Decided::Approved, 0, 7);
        assert_eq!((action.op.as_str(), action.effect, action.undo.as_deref()), ("board.done", EffectClass::LocalWrite, Some("board.undo")));
        let json = serde_json::to_value(&action).unwrap();
        assert_eq!(json["args"], serde_json::json!({ "task": "zysg" }));
        assert_eq!(json["decision"], serde_json::json!("approved"));
        assert_eq!(serde_json::from_value::<Action>(json).unwrap(), action);
    }

    #[test]
    fn an_op_reads_back_from_its_json() {
        let op = Op { spec: find("board.done").unwrap(), args: serde_json::json!({ "task": "zysg" }) };
        let json = serde_json::to_value(&op).unwrap();
        assert_eq!(json, serde_json::json!({ "op": "board.done", "args": { "task": "zysg" } }));
        assert_eq!(serde_json::from_value::<Op>(json).unwrap(), op);
        assert!(serde_json::from_value::<Op>(serde_json::json!({ "op": "board.merge" })).is_err());
        let error = OpError::new(ErrorCode::Ambiguous { candidates: vec![Candidate { id: "a".into(), title: "A".into(), project: None }] }, "which?");
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json, serde_json::json!({ "code": "ambiguous", "candidates": [{ "id": "a", "title": "A" }], "text": "which?" }));
        assert_eq!(serde_json::from_value::<OpError>(json).unwrap(), error);
        let failed = OpReply::Failed(error.clone());
        assert_eq!(serde_json::to_value(&failed).unwrap()["kind"], serde_json::json!("failed"));
        assert_eq!(serde_json::from_value::<OpReply>(serde_json::to_value(&failed).unwrap()).unwrap(), failed);
        assert_eq!(error.exit_code(), code::USAGE);
        assert_eq!(OpError::new(ErrorCode::NotFound, "").exit_code(), code::FAILED);
        assert_eq!(OpError::new(ErrorCode::Unavailable { host: OpHost::Window, queued: true }, "").exit_code(), code::NOT_RUNNING);
    }
}
