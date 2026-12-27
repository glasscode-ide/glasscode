//! Films made with Show me how (docs/show-me-how-design.md, 6.6): what `glasscode video` does.
//! A session writes a storyboard and asks for a sheet and a film of it; the film is the app's, in a
//! folder of its own that no session writes.
//!
//! What draws and shows films is a group of its own (`video`), which the gate allows for every
//! session: the person asked for the film, and nothing but Glasscode's own folder and the
//! storyboard's is written. Two are not in it: `video.make` starts a session and follows the rules
//! for that, and `video.delete` is the person's.
//!
//! They run in the app only: a server session has none of them.

use super::spec::{ArgKind, ArgSpec, At, EffectClass, Noun, OpGroup, OpHost, OpSpec, Retry, Undo};
use super::table_session::{OPEN, START};
use crate::control::Kind;

pub(super) const NOUNS: &[Noun] = &[Noun {
    path: &["video"],
    also: &["videos", "film"],
    unknown: "Unknown video command “{word}”. It has: make, check, guide, lint, preview, render, list, open and delete.",
}];

const fn option(name: &'static str, kind: ArgKind, flags: &'static [&'static str], help: &'static str) -> ArgSpec {
    ArgSpec { name, kind, help, at: At::Flag(flags), ..ArgSpec::OPTION }
}

const fn storyboard(missing: &'static str) -> ArgSpec {
    ArgSpec { name: "storyboard", kind: ArgKind::Text, required: true, help: "the storyboard, a JSON file in .show-me-how/ of this session's worktree", at: At::Rest(0), missing, default: None }
}

const fn film(missing: &'static str) -> ArgSpec {
    ArgSpec { name: "film", kind: ArgKind::Word, required: true, help: "a film's id, or the start of it", at: At::Word(0), missing, default: None }
}

const VOICE: ArgSpec = option("voice", ArgKind::Word, &["voice"], "gemini, system (this computer's own) or none (text and music)");

/// What only looks: the base of their entries.
const LOOK: OpSpec = OpSpec { host: OpHost::Window, v2_only: true, ..OpSpec::READ };

/// What draws, films and shows: the base of their entries.
const VIDEO: OpSpec = OpSpec { group: OpGroup::Video, kind_v1: Kind::Board, ..LOOK };

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "video.make",
        cli: &["video", "make"],
        summary: "start a session that makes a film about a session, a pull request or a topic",
        args: &[
            ArgSpec { name: "topic", kind: ArgKind::Text, help: "what to explain, in your own words (else this session's work)", at: At::Rest(0), ..ArgSpec::OPTION },
            option("session", ArgKind::Session, &["session"], "the session it is about"),
            option("pr", ArgKind::Pr, &["pr"], "the pull request it is about"),
            option("project", ArgKind::Project, &["project"], "a project's name (else the session's own, or the only one)"),
            option("agent", ArgKind::Word, &["agent"], "claude or codex (else the session's own)"),
            option("length", ArgKind::Word, &["length"], "auto (as long as the explanation needs), quick (30 s), standard (60 s), long (2 min) or walkthrough (up to 5 min); else as the settings say"),
            option("tone", ArgKind::Word, &["tone"], "sarcastic, documentary, noir, hype, corporate, bedtime or plain"),
            VOICE,
            option("since", ArgKind::Text, &["since"], "only what happened after this: 2h, 3d, or last-seen (when the person last looked at the session)"),
            option("storyboard_first", ArgKind::Switch, &["storyboard-first"], "show the person the storyboard before the film is recorded (else as their settings say)"),
            OPEN,
        ],
        examples: &["video make [\"<topic>\"] [--session <s>] [--pr <n>] [--project <p>] [--agent claude|codex] [--length auto|quick|standard|long|walkthrough] [--tone <t>] [--voice gemini|system|none] [--since <when>] [--storyboard-first] [--open]"],
        ..OpSpec { host: OpHost::Window, v2_only: true, ..START }
    },
    OpSpec {
        name: "video.check",
        cli: &["video", "check"],
        summary: "what a film needs on this computer, there or not: Node.js, the film engine, ffmpeg and the Gemini key",
        examples: &["video check"],
        ..LOOK
    },
    OpSpec {
        name: "video.guide",
        cli: &["video", "guide"],
        summary: "how to make a film, step by step: read it before you write a storyboard",
        examples: &["video guide"],
        ..LOOK
    },
    OpSpec {
        name: "video.lint",
        cli: &["video", "lint"],
        summary: "check a storyboard for errors",
        args: &[storyboard("video lint <storyboard>")],
        examples: &["video lint <storyboard>"],
        ..LOOK
    },
    OpSpec {
        name: "video.preview",
        cli: &["video", "preview"],
        effect: EffectClass::LocalWrite,
        summary: "draw a storyboard's contact sheet, sheet.png beside it",
        args: &[storyboard("video preview <storyboard> [--at <seconds,seconds>]"), option("at", ArgKind::Word, &["at"], "only the pictures at these seconds, such as 3.2,7")],
        examples: &["video preview <storyboard> [--at <seconds,seconds>]"],
        ..VIDEO
    },
    OpSpec {
        name: "video.render",
        cli: &["video", "render"],
        effect: EffectClass::Create,
        retry: Retry::Verifiable,
        summary: "record and render a storyboard, and keep the film",
        args: &[
            storyboard("video render <storyboard> [--draft] [--voice gemini|system|none]"),
            option("draft", ArgKind::Switch, &["draft"], "half the size, drawn faster"),
            VOICE,
            option("chapter", ArgKind::Word, &["chapter"], "which chapter of how many this is, such as 2/3, when one story has several films"),
        ],
        examples: &["video render <storyboard> [--draft] [--voice gemini|system|none] [--chapter <n/of>]"],
        ..VIDEO
    },
    OpSpec {
        name: "video.list",
        cli: &["video", "list"],
        aliases: &[""],
        summary: "the films on this computer, newest first",
        args: &[
            option("project", ArgKind::Project, &["project"], "only this project's: its name, id or folder"),
            option("session", ArgKind::Session, &["session"], "only those about this session, or made by it"),
            option("pr", ArgKind::Pr, &["pr"], "only those about this pull request"),
        ],
        examples: &["video list [--project <p>] [--session <s>] [--pr <n>]"],
        ..LOOK
    },
    OpSpec {
        name: "video.open",
        cli: &["video", "open"],
        aliases: &["play"],
        effect: EffectClass::Navigate,
        kind_v1: Kind::Show,
        summary: "play a film in your video player, or show its file in its folder",
        args: &[film("video open <film> [--folder]"), option("folder", ArgKind::Switch, &["folder"], "show the file in its folder")],
        examples: &["video open <film> [--folder]"],
        ..VIDEO
    },
    OpSpec {
        name: "video.delete",
        cli: &["video", "delete"],
        aliases: &["remove"],
        effect: EffectClass::Destructive,
        retry: Retry::Verifiable,
        undo: Undo::None,
        human_only: true,
        kind_v1: Kind::Remove,
        summary: "delete a film (for you only)",
        args: &[film("video delete <film>")],
        examples: &["video delete <film>"],
        ..VIDEO
    },
];
