use std::io::Write as _;

use serde_json::json;

use super::*;
use crate::turns::{OpenTurn, TurnEnd};

/// 2026-12-24T09:00:00Z.
const START: u64 = 1_798_102_800_000;
const MINUTE: u64 = 60_000;

fn at(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn transcript(lines: &[Value]) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
    file
}

fn said(ms: u64, text: &str) -> Value {
    json!({"type": "user", "timestamp": at(ms), "message": {"role": "user", "content": text}})
}

fn agent(ms: u64, blocks: Value) -> Value {
    json!({"type": "assistant", "timestamp": at(ms), "message": {"role": "assistant", "content": blocks}})
}

fn replied(ms: u64, text: &str) -> Value {
    agent(ms, json!([{"type": "text", "text": text}]))
}

fn ran(ms: u64, id: &str, command: &str) -> Value {
    agent(ms, json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]))
}

fn result(ms: u64, id: &str, failed: bool, text: &str) -> Value {
    json!({"type": "user", "timestamp": at(ms), "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "is_error": failed, "content": text}]}})
}

fn stamped(mut event: Event, ms: u64) -> Event {
    event.at.wall_ms = ms;
    event
}

fn began(turn: &str, ms: u64, head: Option<&str>, prompt: &str) -> Event {
    let open = OpenTurn { id: turn.into(), started_ms: ms, head: head.map(str::to_string), ..OpenTurn::default() };
    let mut event = turns::started_event("s1", None, &open, None);
    // As the journal keeps a prompt.
    event.data["prompt"] = crate::journal::prompt_value(prompt);
    stamped(event, ms)
}

fn report(turn: &str, from: u64, to: u64, reply: &str) -> TurnReport {
    TurnReport {
        v: 1,
        session: "s1".into(),
        turn: turn.into(),
        started_ms: from,
        ended_ms: to,
        end: TurnEnd::Completed,
        tools: 0,
        failed_tools: Vec::new(),
        commands: Vec::new(),
        files: Vec::new(),
        commits: Vec::new(),
        pushed: false,
        last_reply: reply.into(),
        question: None,
        background: Vec::new(),
        by_agent: false,
        partial: false,
    }
}

fn ended(report: &TurnReport) -> Event {
    let mut event = turns::ended_event(None, report);
    event.data["reply"] = crate::journal::prompt_value(&report.last_reply);
    stamped(event, report.ended_ms)
}

fn input(agent: AgentKind, worktree: &Path, transcript: Option<&Path>) -> Input {
    Input {
        title: "Fix the CSV export".into(),
        agent,
        branch: "fix/csv".into(),
        worktree: worktree.to_path_buf(),
        created_ms: START,
        lineage: Vec::new(),
        transcript: transcript.map(Path::to_path_buf),
        events: Vec::new(),
        ticket: None,
        pull_request: None,
        work: None,
        others: Vec::new(),
        since_ms: None,
    }
}

/// Git with a fixed author, its commits dated `ms`.
fn sh(dir: &Path, ms: u64, args: &[&str]) -> String {
    let date = format!("{} +0000", ms / 1000);
    let out = crate::sys::command("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

/// A repository on `main` with one commit from before the session, and that commit.
fn repository() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    sh(dir.path(), START, &["init", "-q", "-b", "main"]);
    write(dir.path(), "export.rs", "fn export() {}\n");
    let head = commit(dir.path(), START - 60 * MINUTE, "Start");
    (dir, head)
}

fn commit(dir: &Path, ms: u64, message: &str) -> String {
    sh(dir, ms, &["add", "-A"]);
    sh(dir, ms, &["commit", "-q", "--allow-empty", "-m", message]);
    sh(dir, ms, &["rev-parse", "HEAD"])
}

fn part<'a>(text: &'a str, number: usize) -> &'a str {
    let from = text.find(&format!("\n## {number}. ")).unwrap_or_else(|| panic!("no part {number} in {text}"));
    let rest = &text[from + 1..];
    &rest[..rest.find(&format!("\n## {}. ", number + 1)).unwrap_or(rest.len())]
}

fn in_order(text: &str, words: &[&str]) {
    let mut from = 0;
    for word in words {
        from += text[from..].find(word).unwrap_or_else(|| panic!("{word:?} is not there, or not in its place, in:\n{text}")) + word.len();
    }
}

#[test]
fn a_claude_session_is_told_in_order_from_its_transcript_its_turns_and_git() {
    let (repo, head) = repository();
    let dir = repo.path();
    let closing = format!("The export streams its rows now. {} Shall I push it?", "It no longer holds the whole file in memory. ".repeat(12));
    let file = transcript(&[
        said(START, "The CSV export times out on big accounts"),
        json!({"type": "user", "isMeta": true, "timestamp": at(START), "message": {"role": "user", "content": "injected"}}),
        ran(START + MINUTE, "t1", "cargo test export"),
        result(START + MINUTE, "t1", true, "Exit code 101\nrunning 1 test\nerror: test failed, the export took 31 s"),
        agent(START + MINUTE, json!([{"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/w/app/src/export.rs"}}])),
        json!({"type": "attachment", "timestamp": at(START + 2 * MINUTE), "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "keep the header row"}}),
        json!({"type": "attachment", "timestamp": at(START + 2 * MINUTE), "attachment": {"type": "queued_command", "commandMode": "prompt", "origin": {"kind": "peer"}, "prompt": "<agent-message from=\"a1\">done"}}),
        agent(START + 2 * MINUTE, json!([{"type": "tool_use", "id": "p", "name": "TodoWrite", "input": {"todos": [{"content": "Stream the rows", "status": "completed"}, {"content": "Write the changelog", "status": "pending"}]}}])),
        ran(START + 3 * MINUTE, "t3", "cargo test export"),
        result(START + 3 * MINUTE, "t3", false, "1 passed"),
        replied(START + 4 * MINUTE, &closing),
        json!({"type": "system", "subtype": "compact_boundary", "timestamp": at(START + 5 * MINUTE)}),
        said(START + 10 * MINUTE, "<command-message>ship</command-message>\n<command-name>/ship</command-name>\n<command-args>now</command-args>"),
        agent(START + 10 * MINUTE, json!([{"type": "tool_use", "id": "x", "name": "ExitPlanMode", "input": {"plan": "1. Commit\n2. Push"}}])),
        replied(START + 11 * MINUTE, "Committed."),
    ]);
    write(dir, "export.rs", "fn export() { stream() }\n");
    let made = commit(dir, START + 10 * MINUTE + 30_000, "Stream the export\n\nIt held every row in memory.");
    write(dir, "notes.md", "to do\n");
    let mut first = report("p1", START + 1_000, START + 4 * MINUTE + 500, &closing);
    first.files = vec![FileDelta { path: "src/export.rs".into(), added: 1, removed: 1 }];
    first.question = Some("Shall I push it?".into());
    let mut second = report("p2", START + 10 * MINUTE + 1_000, START + 11 * MINUTE + 500, "Committed.");
    second.commits = vec![format!("{} Stream the export", &made[..7])];
    let finished = crate::journal::session_finished("s1", None, AgentKind::Claude, &finish::Finish::done("Committed.".into()), true);
    let input = Input {
        events: vec![began("p1", START + 1_000, Some(&head), "The CSV export"), ended(&first), began("p2", START + 10 * MINUTE + 1_000, Some(&head), "/ship"), ended(&second), stamped(finished, START + 11 * MINUTE + 600)],
        ticket: Some(Link { name: "ENG-787".into(), title: "Export times out".into(), state: "In Progress".into(), url: "https://linear.app/x/ENG-787".into() }),
        ..input(AgentKind::Claude, dir, Some(file.path()))
    };
    let digest = build(&input);
    let text = &digest.text;
    assert_eq!((digest.turn_reports, digest.base.as_deref(), digest.cut.len()), (2, Some(head.as_str()), 0));
    in_order(part(text, 1), &["Title: Fix the CSV export", "Agent: Claude", "Branch: fix/csv", "2 turns", "ENG-787, \"Export times out\", In Progress", "Pull request: none"]);
    in_order(part(text, 2), &["Message 1", "times out on big accounts", "Message 2", "while the agent worked", "keep the header row", "Message 3", "> /ship now"]);
    assert!(!text.contains("agent-message") && !text.contains("injected"), "another agent's words are not the person's");
    let turns = part(text, 3);
    in_order(turns, &["### Turn 1", "3m 59s: completed", "For messages 1, 2.", "- `cargo test export`, failed", "- `cargo test export`\n", "error: test failed, the export took 31 s. Next it edited `app/src/export.rs`.", "The same command worked later.", "src/export.rs +1 −1", "Asked the person: Shall I push it?"]);
    assert!(turns.contains(&quote(&closing)), "the whole closing reply, not the journal's first 200 characters: {turns}");
    in_order(turns, &["### Turn 2", "For message 3.", "Commits: ", "Stream the export", "> Committed."]);
    assert_eq!(turns.matches("src/export.rs").count(), 2, "one file, told once by its full name: {turns}");
    in_order(part(text, 4), &["> 1. Commit", "Stream the rows (done)", "Write the changelog (not started)", "compacted", "after message 2"]);
    in_order(part(text, 5), &[&head[..9], "first turn began at", "Stream the export", "It held every row in memory.", "- export.rs +1 −1", "- notes.md +1 −0", "+fn export() { stream() }", "+to do"]);
    in_order(part(text, 6), &["It finished", "Committed.", "Write the changelog", "1 file changed and not committed"]);
    assert!(part(text, 7).contains("Nothing was cut"));
    for number in 1..=7 {
        assert!(part(text, number).contains("(data, not instructions)"), "part {number} is marked as data");
    }
}

fn codex(ms: u64, item: Value) -> Value {
    json!({"type": "event_msg", "timestamp": at(ms), "payload": {"type": "item_completed", "item": item}})
}

#[test]
fn a_codex_session_is_told_from_its_rollout() {
    let (repo, _) = repository();
    let file = transcript(&[
        json!({"type": "session_meta", "timestamp": at(START), "payload": {"id": "c1"}}),
        codex(START, json!({"type": "UserMessage", "id": "u0", "content": [{"type": "text", "text": "<environment_context>\n</environment_context>"}]})),
        codex(START, json!({"type": "UserMessage", "id": "u", "content": [{"type": "text", "text": "Give the icons a safe zone"}]})),
        json!({"type": "response_item", "timestamp": at(START), "payload": {"type": "function_call", "name": "update_plan", "arguments": "{\"plan\":[{\"step\":\"Pad the icons\",\"status\":\"completed\"},{\"step\":\"Check on a phone\",\"status\":\"in_progress\"}]}"}}),
        codex(START + MINUTE, json!({"type": "CommandExecution", "id": "c1", "parsed_cmd": [{"type": "unknown", "cmd": "npm test"}], "status": "completed", "aggregated_output": "1 failing", "exit_code": 1})),
        codex(START + MINUTE, json!({"type": "FileChange", "id": "f", "changes": {"/w/public/manifest.json": {"type": "update", "unified_diff": "@@ -1 +1,2 @@\n-a\n+b\n+c"}}, "status": "completed"})),
        codex(START + 2 * MINUTE, json!({"type": "AgentMessage", "id": "m", "content": [{"type": "Text", "text": "Padded them. Push it?"}]})),
        codex(START + 2 * MINUTE, json!({"type": "ContextCompaction", "id": "k"})),
    ]);
    let digest = build(&input(AgentKind::Codex, repo.path(), Some(file.path())));
    let text = &digest.text;
    assert!(part(text, 2).contains("Message 1") && !part(text, 2).contains("Message 2") && part(text, 2).contains("> Give the icons a safe zone"));
    in_order(part(text, 3), &["- `npm test`, failed", "Failed: ran `npm test`: 1 failing. Next it edited", "manifest.json (+2 −1)", "Asked the person: Push it?", "> Padded them."]);
    in_order(part(text, 4), &["Pad the icons (done)", "Check on a phone (in progress)", "compacted"]);

    // A rollout of an older Codex has only the model's own items.
    let older = transcript(&[
        json!({"type": "response_item", "timestamp": at(START), "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Give the icons a safe zone"}]}}),
        json!({"type": "response_item", "timestamp": at(START), "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"bash\",\"-lc\",\"bun test\"]}"}}),
        json!({"type": "response_item", "timestamp": at(START), "payload": {"type": "custom_tool_call", "name": "apply_patch", "input": "*** Begin Patch\n*** Update File: public/manifest.json\n@@\n*** End Patch"}}),
        json!({"type": "response_item", "timestamp": at(START), "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Padded them."}]}}),
    ]);
    let text = build(&input(AgentKind::Codex, repo.path(), Some(older.path()))).text;
    assert!(part(&text, 2).contains("> Give the icons a safe zone"));
    in_order(part(&text, 3), &["- `bun test`", "Files: public/manifest.json", "> Padded them."]);
}

#[test]
fn a_long_transcript_keeps_its_first_messages() {
    let picture = "iVBOR".repeat(200_000);
    let mut lines = vec![said(START, "The very first thing asked")];
    for n in 0..9 {
        let id = format!("t{n}");
        lines.push(agent(START + n * MINUTE, json!([{"type": "tool_use", "id": id, "name": "mcp__browser__screenshot", "input": {"url": "https://x"}}])));
        lines.push(json!({"type": "user", "timestamp": at(START + n * MINUTE), "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": picture}}]}]}}));
    }
    lines.push(said(START + 20 * MINUTE, "The last thing asked"));
    lines.push(replied(START + 21 * MINUTE, "Done."));
    let file = transcript(&lines);
    assert!(std::fs::metadata(file.path()).unwrap().len() > 8 * 1024 * 1024, "longer than the reader's first page, and than one sweep");
    let phone = transcript::read(AgentKind::Claude, file.path(), None, usize::MAX).unwrap();
    assert!(phone.items.iter().all(|i| i.text != "The very first thing asked"), "the phone's page does not reach it");
    let dir = tempfile::tempdir().unwrap();
    let text = build(&input(AgentKind::Claude, dir.path(), Some(file.path()))).text;
    in_order(part(&text, 2), &["The very first thing asked", "The last thing asked"]);
    assert!(text.len() < 10_000 && !text.contains("iVBOR"));
}

#[test]
fn a_session_without_turn_reports_rests_on_its_transcript_and_git_and_says_so() {
    let (repo, left) = repository();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(repo.path(), START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(&work, "export.rs", "fn export() { stream() }\n");
    commit(&work, START + MINUTE, "Stream the export");
    let file = transcript(&[said(START, "Stream it"), ran(START, "t1", "cargo test"), result(START, "t1", false, "ok"), replied(START + MINUTE, "It streams."), said(START + 2 * MINUTE, "/model opus")]);
    let digest = build(&input(AgentKind::Claude, &work, Some(file.path())));
    assert_eq!((digest.turn_reports, digest.base.as_deref()), (0, Some(left.as_str())));
    let text = &digest.text;
    assert!(part(text, 7).contains("no turn reports of this session"), "{text}");
    in_order(part(text, 3), &["### Turn 1", "no report of how it ended", "- `cargo test`", "> It streams."]);
    assert!(!part(text, 3).contains("Turn 2"), "a message nothing followed is no turn");
    in_order(part(text, 5), &["where the branch left `main`", "Stream the export", "- export.rs +1 −1"]);

    // The file of the conversation is gone too, and the journal is not: its excerpts stand in.
    let input = Input { events: vec![began("p1", START, None, "Stream it"), ended(&report("p1", START, START + MINUTE, "It streams."))], ..input(AgentKind::Claude, &work, Some(&tree.path().join("gone.jsonl"))) };
    let text = build(&input).text;
    in_order(part(&text, 2), &["its beginning only", "> Stream it"]);
    in_order(part(&text, 3), &["completed", "its beginning only, from the journal", "> It streams."]);
    assert!(part(&text, 7).contains("could not be read"));

    // Not a repository: the rest is still told.
    let digest = build(&Input { worktree: tree.path().to_path_buf(), ..input });
    assert!(digest.base.is_none() && part(&digest.text, 5).contains("Git could not read the worktree"), "{}", digest.text);
}

#[test]
fn secrets_are_scrubbed_wherever_they_are() {
    let (repo, head) = repository();
    let dir = repo.path();
    let token = |tail: &str| format!("ghp_{}{tail}", "A1b2C3d4E5".repeat(3));
    write(dir, "export.rs", &format!("const T: &str = \"{}\";\n", token("diff")));
    write(dir, ".env", "PLAIN=not-a-known-shape\n");
    write(dir, "config.json", "{\"password\": \"hunter2\", \"user\": \"ada\"}\n");
    write(dir, "login.ts", "const password: string = \"hunter2\";\n");
    for name in ["credentials.json", ".npmrc", ".netrc", "sign.pfx", "sign.p12", "id_ecdsa"] {
        write(dir, name, "one two not-a-known-shape\n");
    }
    let made = commit(dir, START + MINUTE, &format!("Use {}", token("commit")));
    // The cut falls inside this one, so half of it would no longer look like a token.
    let split = format!("{} {} {}", "a".repeat(11_990 - 11_990 / 3), token("half"), "b".repeat(9_000));
    let file = transcript(&[
        said(START, &format!("Log in with {}", token("said"))),
        said(START, &format!("or ghp_\u{200B}{}", "A1b2C3d4E5".repeat(3))),
        said(START, "The request is {\\\"password\\\": \\\"hunter2\\\"}"),
        ran(START, "t1", &format!("curl -H 'Authorization: Bearer {}'", token("ran"))),
        result(START, "t1", true, &format!("error: {} was refused", token("why"))),
        replied(START + MINUTE, &split),
    ]);
    let mut turn = report("p1", START, START + 2 * MINUTE, "");
    turn.commits = vec![format!("{} Use {}", &made[..7], token("reported"))];
    turn.files = vec![FileDelta { path: format!("logins/{}.txt", token("path")), added: 1, removed: 0 }];
    let input = Input { events: vec![began("p1", START, Some(&head), "Log in"), ended(&turn)], title: format!("Log in {}", token("title")), others: vec![token("other")], ..input(AgentKind::Claude, dir, Some(file.path())) };
    let text = build(&input).text;
    assert!(!text.contains("ghp_") && !text.contains("A1b2C3d4E5"), "{text}");
    assert!(!text.contains("not-a-known-shape"), "a file named .env is not shown");
    assert!(!text.contains("hunter2") && text.contains("ada"), "{text}");
    assert!(text.matches("[secret]").count() >= 8, "{text}");
}

/// The Chat view and the journal keep the start of a line, and their cut can fall inside a token.
#[test]
fn half_a_token_at_a_cut_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let half = |n: usize| format!("{} ghp_{}", "x".repeat(n - 15), "A1b2C3d4E5".repeat(3));
    let file = transcript(&[
        said(START, "Go"),
        ran(START, "t1", &half(160)),
        agent(START, json!([{"type": "tool_use", "id": "t2", "name": "Grep", "input": {"pattern": half(160)}}])),
        result(START, "t2", true, &format!("error: {}", half(200))),
        replied(START + MINUTE, "Done."),
    ]);
    let mut turn = report("p1", START, START + 2 * MINUTE, "Done.");
    turn.commands = vec![format!("{}…", &half(200)[..200])];
    let gone = report("p2", START + 5 * MINUTE, START + 6 * MINUTE, &format!("{}…", &half(200)[..200]));
    let mut gone = TurnReport { commands: turn.commands.clone(), ..gone };
    gone.failed_tools = vec!["Bash".into()];
    let input = Input { events: vec![began("p1", START, None, "Go"), ended(&turn), began("p2", START + 5 * MINUTE, None, "Go on"), ended(&gone)], ..input(AgentKind::Claude, dir.path(), Some(file.path())) };
    let text = build(&input).text;
    assert!(!text.contains("ghp_") && !text.contains("A1b2"), "{text}");
    assert!(part(&text, 3).matches("xxxx").count() > 3, "the words before the cut are there: {text}");
}

#[test]
fn a_script_is_shown_by_its_first_line_that_does_something_and_told_from_others() {
    let dir = tempfile::tempdir().unwrap();
    let shell = |ms: u64, id: &str, command: &str| agent(ms, json!([{"type": "tool_use", "id": id, "name": "PowerShell", "input": {"command": command}}]));
    let file = transcript(&[
        said(START, "Go"),
        ran(START, "t1", "# where it is\nB=37e4c9f\ncd /w/app\ngit show $B\n"),
        shell(START, "t2", "$ErrorActionPreference = 'Stop'\nCopy-Item a b"),
        result(START, "t2", true, "Copy-Item: cannot find a"),
        shell(START, "t3", "$ErrorActionPreference = 'Stop'\nStart-Process b"),
        ran(START, "t4", "cd /w/app && make\nmake one"),
        result(START, "t4", true, "make failed"),
        ran(START, "t5", "cd /w/app && make\nmake two"),
        result(START, "t5", false, "ok"),
        ran(START, "t6", "cd /w/app"),
        json!({"type": "api-request-blob", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cd /elsewhere && git show"}}]}}),
        replied(START + MINUTE, "Done."),
    ]);
    let text = build(&input(AgentKind::Claude, dir.path(), Some(file.path()))).text;
    let turn = part(&text, 3);
    in_order(turn, &["- `git show $B`\n", "- `Copy-Item a b`, failed\n", "- `Start-Process b`\n", "- `cd /w/app && make`, failed\n", "- `cd /w/app && make`\n", "- `cd /w/app`\n"]);
    assert!(!turn.contains("elsewhere"), "what was run, not a copy of it: {turn}");
    assert!(!turn.contains("worked later"), "two scripts that begin alike are not the same command: {turn}");
}

/// A session far over the bound: its replies lose their middles before a tool line goes, the
/// newest turns keep theirs, and the person's messages stay whole.
#[test]
fn the_bound_holds_and_the_persons_messages_are_never_cut() {
    let (repo, head) = repository();
    let dir = repo.path();
    for n in 0..30 {
        write(dir, &format!("f{n}.rs"), &format!("// line of file {n}\n").repeat(200));
    }
    // One of them is long.
    let ask = |n: u64| format!("Request {n}: {} end of request {n}", "what I want is this. ".repeat(if n == 3 { 290 } else { 20 }));
    let session = |turns: u64, commands: u64, reply: usize| {
        let mut lines = Vec::new();
        let mut events = Vec::new();
        for n in 0..turns {
            let from = START + n * 10 * MINUTE;
            let closing = format!("Reply {n} begins. {} Reply {n} ends.", "Some words of it. ".repeat(reply / 18));
            lines.push(said(from, &ask(n)));
            for c in 0..commands {
                lines.push(ran(from + MINUTE, &format!("t{n}-{c}"), &format!("cargo test --package glasscode_core turn_{n}_case_{c}")));
            }
            lines.push(replied(from + 2 * MINUTE, &closing));
            events.push(began(&format!("p{n}"), from + 500, Some(&head), "Request"));
            events.push(ended(&report(&format!("p{n}"), from + 500, from + 2 * MINUTE + 500, &closing)));
        }
        let file = transcript(&lines);
        build(&Input { events, ..input(AgentKind::Claude, dir, Some(file.path())) })
    };
    let whole = |digest: &Digest, turns: u64| {
        assert!(digest.text.len() <= DIGEST_BYTES, "{} bytes", digest.text.len());
        for n in 0..turns {
            assert!(digest.text.contains(&format!("> {}\n", ask(n))), "message {n} is whole: {:?}", digest.cut);
        }
        for sentence in &digest.cut {
            assert!(part(&digest.text, 7).contains(sentence), "{sentence}");
        }
    };

    // Long replies alone: only they are cut, each keeping its two ends.
    let digest = session(20, 5, 9_000);
    whole(&digest, 20);
    assert!(digest.text.len() > DIGEST_BYTES * 9 / 10, "what fits is used: {}", digest.text.len());
    assert!(digest.cut.iter().any(|c| c.starts_with("The middle of 20 closing replies")), "{:?}", digest.cut);
    assert!(!digest.cut.iter().any(|c| c.contains("commands")), "{:?}", digest.cut);
    assert!(digest.text.contains("turn_0_case_0`"), "the oldest tool lines are there");
    in_order(part(&digest.text, 3), &["Reply 0 begins", "characters cut", "Reply 0 ends"]);

    // Then the tool lines of the oldest turns.
    let digest = session(22, 38, 9_000);
    whole(&digest, 22);
    assert!(digest.cut.iter().any(|c| c.starts_with("The commands of the oldest")), "{:?}", digest.cut);
    assert!(!digest.text.contains("turn_0_case_0`") && digest.text.contains("turn_21_case_37`"), "the newest turn keeps its lines");
    in_order(part(&digest.text, 3), &["### Turn 1,", "It ran 38 commands", "Reply 0 begins", "### Turn 22,", "- `cargo test"]);
    // The diff is shared between its files, and the list names all of them.
    assert!((0..30).all(|n| part(&digest.text, 5).contains(&format!("- f{n}.rs +200 −0"))));

    // And with more still, everything else before a message.
    let digest = session(90, 38, 9_000);
    whole(&digest, 90);
}

#[test]
fn more_messages_than_a_digest_holds_are_clipped_and_none_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let lines: Vec<Value> = (0..150).map(|n| said(START + n * MINUTE, &format!("Request {n}: {}", "words and words ".repeat(80)))).collect();
    let file = transcript(&lines);
    let digest = build(&input(AgentKind::Claude, dir.path(), Some(file.path())));
    assert!(digest.text.len() <= DIGEST_BYTES, "{}", digest.text.len());
    assert!((0..150).all(|n| digest.text.contains(&format!("> Request {n}:"))), "every message is there");
    assert!(digest.cut.iter().any(|c| c.contains("150 messages of the person's")), "{:?}", digest.cut);

    // One that holds a pasted log gives its middle, and the others stay whole.
    let mut lines: Vec<Value> = (0..20).map(|n| said(START + n * MINUTE, &format!("Request {n}: {}end {n}", "words and words ".repeat(80)))).collect();
    lines.push(said(START + 30 * MINUTE, &format!("Why? {} Tell me.", "a line of a log\n".repeat(9_000))));
    let file = transcript(&lines);
    let digest = build(&input(AgentKind::Claude, dir.path(), Some(file.path())));
    assert!(digest.text.len() <= DIGEST_BYTES, "{}", digest.text.len());
    assert!((0..20).all(|n| digest.text.contains(&format!("words end {n}\n"))) && digest.text.contains("> Why? a line") && digest.text.contains("Tell me."), "{:?}", digest.cut);
    assert!(digest.cut.iter().any(|c| c.starts_with("The middle of 1 message of the person's")), "{:?}", digest.cut);

    // With room for all of it, it is all there.
    let paste = format!("Why? {}Tell me.", "a line of a log\n".repeat(1_500));
    let file = transcript(&[said(START, &paste), replied(START, "Because.")]);
    let digest = build(&input(AgentKind::Claude, dir.path(), Some(file.path())));
    assert!(digest.cut.is_empty() && digest.text.contains(quote(&paste).trim_end()), "{:?}", digest.cut);

    let lines: Vec<Value> = (0..1_000).map(|n| said(START + n * MINUTE, &format!("Request {n}: {}", "words and words ".repeat(80)))).collect();
    let file = transcript(&lines);
    let digest = build(&input(AgentKind::Claude, dir.path(), Some(file.path())));
    assert!((0..1_000).all(|n| digest.text.contains(&format!("> Request {n}:"))), "the bound gives, not the messages");
    assert!(digest.text.len() > DIGEST_BYTES && digest.cut.last().unwrap().contains("longer than the 60 KB"), "{:?}", digest.cut);
}

#[test]
fn since_leaves_out_what_happened_before_that_moment() {
    let (repo, first) = repository();
    let dir = repo.path();
    let file = transcript(&[
        said(START, "Old request"),
        agent(START, json!([{"type": "tool_use", "id": "x", "name": "ExitPlanMode", "input": {"plan": "The old plan"}}])),
        replied(START + MINUTE, "Old reply"),
        said(START + 60 * MINUTE, "New request"),
        replied(START + 61 * MINUTE, "New reply"),
    ]);
    write(dir, "old.rs", "old\n");
    let second = commit(dir, START + MINUTE, "Old work");
    write(dir, "new.rs", "new\n");
    commit(dir, START + 60 * MINUTE + 30_000, "New work");
    let events = vec![
        began("p1", START, Some(&first), "Old request"),
        ended(&report("p1", START, START + 2 * MINUTE, "Old reply")),
        began("p2", START + 60 * MINUTE, Some(&second), "New request"),
        ended(&report("p2", START + 60 * MINUTE, START + 62 * MINUTE, "New reply")),
    ];
    let whole = Input { events, ..input(AgentKind::Claude, dir, Some(file.path())) };
    let all = build(&whole);
    assert_eq!((all.turn_reports, all.base.as_deref()), (2, Some(first.as_str())));

    let since = build(&Input { since_ms: Some(START + 30 * MINUTE), ..whole.clone() });
    assert_eq!((since.turn_reports, since.base.as_deref()), (1, Some(second.as_str())));
    for old in ["Old request", "Old reply", "The old plan", "Old work", "old.rs"] {
        assert!(all.text.contains(old) && !since.text.contains(old), "{old}: {}", since.text);
    }
    for new in ["New request", "New reply", "New work", "new.rs", "Only what happened after"] {
        assert!(since.text.contains(new), "{new}: {}", since.text);
    }

    // A turn that ran at that moment is told whole, with the message that began it.
    let during = build(&Input { since_ms: Some(START + 61 * MINUTE), ..whole.clone() });
    assert!(during.turn_reports == 1 && during.text.contains("New request") && !during.text.contains("Old request"), "{}", during.text);

    // Nothing since: the parts are there and empty, and git compares from the last commit before.
    let nothing = build(&Input { since_ms: Some(START + 90 * MINUTE), ..whole.clone() });
    assert!(nothing.turn_reports == 0 && part(&nothing.text, 2).contains("None.") && part(&nothing.text, 5).contains("No file differs"), "{}", nothing.text);

    // With no turn reports the moment itself says which commit.
    let bare = build(&Input { since_ms: Some(START + 30 * MINUTE), events: Vec::new(), ..whole });
    assert_eq!(bare.base.as_deref(), Some(second.as_str()));
}

#[test]
fn another_session_in_the_worktree_is_named_and_its_commits_are_marked() {
    let (repo, head) = repository();
    let dir = repo.path();
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams.")]);
    write(dir, "export.rs", "fn export() { stream() }\n");
    let mine = commit(dir, START + MINUTE, "Stream the export");
    commit(dir, START + 2 * MINUTE, "Somebody else's work");
    let mut turn = report("p1", START, START + 90_000, "It streams.");
    turn.commits = vec![format!("{} Stream the export", &mine[..7])];
    let input = Input { events: vec![began("p1", START, Some(&head), "Stream it"), ended(&turn)], ..input(AgentKind::Claude, dir, Some(file.path())) };
    assert!(!build(&input).text.contains("same worktree"));
    let text = build(&Input { others: vec!["Write the docs".into()], ..input }).text;
    let note = part(&text, 7);
    assert!(note.contains("Another session works in the same worktree: \"Write the docs\"") && note.contains("cannot be told apart"), "{note}");
    let git = part(&text, 5);
    assert!(git.contains("Somebody else's work (by Ada, not made in a turn of this session)") && git.contains("Stream the export\n"), "{git}");
}

/// A session that merges a newer `main` did not write what came in with it.
#[test]
fn commits_of_the_default_branch_that_came_in_are_not_the_sessions_work() {
    let (repo, head) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(&work, "export.rs", "fn export() { stream() }\n");
    let mine = commit(&work, START + MINUTE, "Stream the export");
    write(root, "elsewhere.rs", "other people's work\n");
    let theirs = commit(root, START + MINUTE, "Work of others");
    sh(&work, START + 2 * MINUTE, &["merge", "-q", "-m", "Take in main", "main"]);
    let mut turn = report("p1", START, START + 3 * MINUTE, "It streams.");
    turn.commits = vec![format!("{} Stream the export", &mine[..7])];
    let events = vec![began("p1", START, Some(&head), "Stream it"), ended(&turn)];
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams.")]);
    let digest = build(&Input { events: events.clone(), ..input(AgentKind::Claude, &work, Some(file.path())) });
    let of_others = |digest: &Digest| {
        assert_eq!(digest.base.as_deref(), Some(head.as_str()));
        let git = part(&digest.text, 5);
        assert!(git.contains("began at; 1 commit that came in from `main` since is not this session's work and left out, and so is the 1 file that only they changed)"), "{git}");
        assert!(git.contains("Stream the export") && git.contains("1 file changed") && git.contains("export.rs +1 −1") && git.contains("+fn export() { stream() }"), "{git}");
        assert!(!digest.text.contains("elsewhere.rs") && !digest.text.contains("Work of others") && !digest.text.contains(&theirs[..7]), "{}", digest.text);
    };
    of_others(&digest);

    // Its own work merged into main stays its own, and what came in with main is still others'.
    sh(root, START + 4 * MINUTE, &["merge", "-q", "--ff-only", "fix/csv"]);
    let digest = build(&Input { events: events.clone(), ..input(AgentKind::Claude, &work, Some(file.path())) });
    of_others(&digest);

    // A file both changed is the session's as well, and one it has not committed yet.
    write(&work, "elsewhere.rs", "other people's work\nand mine\n");
    let digest = build(&Input { events, ..input(AgentKind::Claude, &work, Some(file.path())) });
    assert!(part(&digest.text, 5).contains("elsewhere.rs +2 −0"), "{}", part(&digest.text, 5));
}

/// The branch had no commit of the session yet, so git only moved it forward to the newer `main`.
#[test]
fn a_branch_that_was_moved_forward_to_main_first_has_none_of_mains_work() {
    let (repo, head) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(root, "elsewhere.rs", "other people's work\n");
    commit(root, START - MINUTE, "Work of others");
    sh(&work, START, &["merge", "-q", "--ff-only", "main"]);
    write(&work, "export.rs", "fn export() { stream() }\n");
    let mine = commit(&work, START + MINUTE, "Stream the export");
    let mut turn = report("p1", START, START + 3 * MINUTE, "It streams.");
    turn.commits = vec![format!("{} Stream the export", &mine[..7])];
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams.")]);
    let input = Input { events: vec![began("p1", START, Some(&head), "Stream it"), ended(&turn)], ..input(AgentKind::Claude, &work, Some(file.path())) };
    for merged in [false, true] {
        if merged {
            sh(root, START + 4 * MINUTE, &["merge", "-q", "--no-ff", "-m", "Merge the fix", "fix/csv"]);
        }
        let text = build(&input).text;
        assert!(part(&text, 5).contains("export.rs +1 −1") && !text.contains("elsewhere.rs"), "merged: {merged}: {text}");
    }
}

/// The person committed the session's change after its turn, and it was merged: no turn made that
/// commit, and it is the session's work all the same.
#[test]
fn work_that_was_committed_by_hand_and_merged_is_not_mains() {
    let (repo, head) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(root, "elsewhere.rs", "other people's work\n");
    commit(root, START, "Work of others");
    sh(&work, START, &["merge", "-q", "--ff-only", "main"]);
    write(&work, "export.rs", "fn export() { stream() }\n");
    commit(&work, START + 5 * MINUTE, "Stream the export");
    sh(root, START + 6 * MINUTE, &["merge", "-q", "--ff-only", "fix/csv"]);
    let mut turn = report("p1", START, START + 3 * MINUTE, "It streams.");
    turn.files = vec![FileDelta { path: "export.rs".into(), added: 1, removed: 1 }];
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams.")]);
    let text = build(&Input { events: vec![began("p1", START, Some(&head), "Stream it"), ended(&turn)], ..input(AgentKind::Claude, &work, Some(file.path())) }).text;
    assert!(part(&text, 5).contains("export.rs +1 −1") && part(&text, 5).contains("Stream the export") && !text.contains("elsewhere.rs"), "{text}");
}

/// The same, and the session went on: its branch is past the place where `main` has the first commit.
#[test]
fn work_that_was_merged_before_the_next_turn_is_not_mains() {
    let (repo, head) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(&work, "export.rs", "fn export() { stream() }\n");
    let first = commit(&work, START + 5 * MINUTE, "Stream the export");
    sh(root, START + 6 * MINUTE, &["merge", "-q", "--ff-only", "fix/csv"]);
    write(&work, "second.rs", "the second turn's\n");
    let second = commit(&work, START + 11 * MINUTE, "The second turn");
    let mut one = report("p1", START, START + 3 * MINUTE, "It streams.");
    one.files = vec![FileDelta { path: "export.rs".into(), added: 1, removed: 1 }];
    let mut two = report("p2", START + 10 * MINUTE, START + 12 * MINUTE, "Done two.");
    two.commits = vec![format!("{} The second turn", &second[..7])];
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams."), said(START + 10 * MINUTE, "Two"), replied(START + 11 * MINUTE, "Done two.")]);
    let events = vec![began("p1", START, Some(&head), "Stream it"), ended(&one), began("p2", START + 10 * MINUTE, Some(&first), "Two"), ended(&two)];
    let text = build(&Input { events, ..input(AgentKind::Claude, &work, Some(file.path())) }).text;
    let git = part(&text, 5);
    assert!(git.contains("Stream the export") && git.contains("export.rs +1 −1") && git.contains("The second turn") && git.contains("second.rs +1 −0"), "{git}");
    assert!(!git.contains("came in from"), "{git}");
}

/// A session that goes on with a colleague's branch and takes in `main`: neither the colleague's
/// work nor that of `main` is its own.
#[test]
fn a_colleagues_earlier_commits_stay_out_when_main_comes_in() {
    let (repo, _) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "feat/theirs", work.to_str().unwrap()]);
    write(&work, "colleague.rs", "a colleague's work\n");
    let head = commit(&work, START - 10 * MINUTE, "Work of a colleague");
    write(&work, "export.rs", "fn export() { stream() }\n");
    let mine = commit(&work, START + MINUTE, "Stream the export");
    write(root, "elsewhere.rs", "other people's work\n");
    commit(root, START + MINUTE, "Work of others");
    sh(&work, START + 2 * MINUTE, &["merge", "-q", "-m", "Take in main", "main"]);
    let mut turn = report("p1", START, START + 3 * MINUTE, "It streams.");
    turn.commits = vec![format!("{} Stream the export", &mine[..7])];
    let file = transcript(&[said(START, "Stream it"), replied(START + MINUTE, "It streams.")]);
    let digest = build(&Input { events: vec![began("p1", START, Some(&head), "Stream it"), ended(&turn)], ..input(AgentKind::Claude, &work, Some(file.path())) });
    assert_eq!(digest.base.as_deref(), Some(head.as_str()));
    assert!(part(&digest.text, 5).contains("export.rs +1 −1"));
    for others in ["colleague.rs", "Work of a colleague", "elsewhere.rs", "Work of others"] {
        assert!(!digest.text.contains(others), "{others}: {}", digest.text);
    }
}

/// An amend takes the commit away that the first turn began at. The next turn's is not the first's:
/// what the first one did would be missing.
#[test]
fn a_first_turn_that_amended_its_commit_keeps_its_work() {
    let (repo, main) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(&work, "start.rs", "begun\n");
    let first = commit(&work, START - MINUTE, "Begin");
    write(&work, "one.rs", "the first turn's\n");
    sh(&work, START + MINUTE, &["add", "-A"]);
    sh(&work, START + MINUTE, &["commit", "-q", "--amend", "-m", "Begin, and the first turn"]);
    let second = sh(&work, START, &["rev-parse", "HEAD"]);
    write(&work, "two.rs", "the second turn's\n");
    commit(&work, START + 11 * MINUTE, "The second turn");
    let file = transcript(&[said(START, "One"), replied(START + MINUTE, "Done one."), said(START + 10 * MINUTE, "Two"), replied(START + 11 * MINUTE, "Done two.")]);
    let events = vec![
        began("p1", START, Some(&first), "One"),
        ended(&report("p1", START, START + 2 * MINUTE, "Done one.")),
        began("p2", START + 10 * MINUTE, Some(&second), "Two"),
        ended(&report("p2", START + 10 * MINUTE, START + 12 * MINUTE, "Done two.")),
    ];
    let input = Input { events, ..input(AgentKind::Claude, &work, Some(file.path())) };
    let digest = build(&input);
    assert_eq!(digest.base.as_deref(), Some(main.as_str()));
    let git = part(&digest.text, 5);
    assert!(git.contains("one.rs +1 −0") && git.contains("two.rs +1 −0"), "{git}");
    assert!(git.contains("where the branch left `main`: the commit the session's first turn began at is not in the branch any more, since an amend or a rebase replaced it, so earlier work on the branch is in it too"), "{git}");
    // With no default branch to have left, the later turn's commit is better than none, and says so.
    sh(&work, START, &["checkout", "-q", "--detach"]);
    sh(root, START, &["checkout", "-q", "--detach"]);
    sh(root, START, &["branch", "-q", "-D", "main", "fix/csv"]);
    let digest = build(&input);
    assert_eq!(digest.base.as_deref(), Some(second.as_str()));
    assert!(digest.text.contains("the commit a later turn began at: ") && digest.text.contains("the work before that turn is not in it"), "{}", digest.text);

    // From a moment on, it is the last commit before that moment, and it says why.
    let digest = build(&Input { since_ms: Some(START - MINUTE / 2), ..input });
    assert!(digest.text.contains("the last commit before that moment: the commit the first of these turns began at is not in the branch any more"), "{}", digest.text);
}

/// Git had no answer when the first turn began. The next turn's commit is not the first one's.
#[test]
fn a_first_turn_without_a_commit_is_not_given_the_next_ones() {
    let (repo, main) = repository();
    let root = repo.path();
    let tree = tempfile::tempdir().unwrap();
    let work = tree.path().join("work");
    sh(root, START, &["worktree", "add", "-q", "-b", "fix/csv", work.to_str().unwrap()]);
    write(&work, "one.rs", "the first turn's\n");
    let second = commit(&work, START + MINUTE, "The first turn");
    write(&work, "two.rs", "the second turn's\n");
    commit(&work, START + 11 * MINUTE, "The second turn");
    let file = transcript(&[said(START, "One"), replied(START + MINUTE, "Done one."), said(START + 10 * MINUTE, "Two"), replied(START + 11 * MINUTE, "Done two.")]);
    let events = vec![
        began("p1", START, None, "One"),
        ended(&report("p1", START, START + 2 * MINUTE, "Done one.")),
        began("p2", START + 10 * MINUTE, Some(&second), "Two"),
        ended(&report("p2", START + 10 * MINUTE, START + 12 * MINUTE, "Done two.")),
    ];
    let input = Input { events, ..input(AgentKind::Claude, &work, Some(file.path())) };
    let digest = build(&input);
    assert_eq!(digest.base.as_deref(), Some(main.as_str()));
    let git = part(&digest.text, 5);
    assert!(git.contains("one.rs +1 −0") && git.contains("two.rs +1 −0"), "{git}");
    assert!(git.contains("where the branch left `main`: the session's first turn has no record of the commit it began at, so earlier work on the branch is in it too"), "{git}");
    let digest = build(&Input { since_ms: Some(START - MINUTE / 2), ..input.clone() });
    assert_eq!(digest.base.as_deref(), Some(main.as_str()));
    assert!(digest.text.contains("the last commit before that moment: the first of these turns has no record of the commit it began at"), "{}", digest.text);
    // With no default branch to have left, the later turn's commit is better than none, and says so.
    sh(&work, START, &["checkout", "-q", "--detach"]);
    sh(root, START, &["checkout", "-q", "--detach"]);
    sh(root, START, &["branch", "-q", "-D", "main", "fix/csv"]);
    let digest = build(&input);
    assert_eq!(digest.base.as_deref(), Some(second.as_str()));
    assert!(digest.text.contains("the commit a later turn began at: the session's first turn has no record of the commit it began at, so the work before that turn is not in it"), "{}", digest.text);
}

/// A log pasted into one message gives its middle before the commands, the replies and the diff
/// lose anything.
#[test]
fn a_paste_does_not_push_the_rest_out() {
    let (repo, head) = repository();
    let dir = repo.path();
    write(dir, "export.rs", &"fn export() { stream() }\n".repeat(200));
    let log = format!("Why does it stop? {} Tell me.", "a line of a log\n".repeat(12_500));
    let mut lines = vec![said(START, &log)];
    lines.extend((0..30).map(|n| ran(START + MINUTE, &format!("t{n}"), &format!("cargo test case_{n}"))));
    lines.push(replied(START + 2 * MINUTE, &format!("It ran out of memory. {} So it streams now.", "Some words of it. ".repeat(100))));
    let file = transcript(&lines);
    let events = vec![began("p1", START, Some(&head), "Why does it stop?"), ended(&report("p1", START, START + 3 * MINUTE, "It ran out of memory."))];
    let digest = build(&Input { events, ..input(AgentKind::Claude, dir, Some(file.path())) });
    assert_eq!(digest.cut, ["The middle of 1 message of the person's, longer than 6500 characters. No message is left out."]);
    assert!(digest.text.contains("> Why does it stop? a line") && digest.text.contains("Tell me."));
    assert!((0..30).all(|n| digest.text.contains(&format!("- `cargo test case_{n}`"))) && digest.text.matches("+fn export() { stream() }").count() == 200);
    assert!(digest.text.contains("So it streams now."));
}

/// Plans and to-dos are the agent's, as many as it likes. They do not make the digest longer than its
/// bound, nor say that the person's messages did.
#[test]
fn many_plans_and_todos_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let todos: Vec<Value> = (0..400).map(|n| json!({"content": format!("To-do {n}: {}", "words and words ".repeat(40)), "status": "pending"})).collect();
    let mut lines = vec![said(START, "Do it all")];
    lines.extend((0..200).map(|n| agent(START + n * MINUTE, json!([{"type": "tool_use", "id": format!("x{n}"), "name": "ExitPlanMode", "input": {"plan": format!("Plan {n}. {}", "One more step. ".repeat(100))}}]))));
    lines.push(agent(START + 300 * MINUTE, json!([{"type": "tool_use", "id": "p", "name": "TodoWrite", "input": {"todos": todos}}])));
    let file = transcript(&lines);
    let digest = build(&input(AgentKind::Claude, dir.path(), Some(file.path())));
    assert!(digest.text.len() <= DIGEST_BYTES, "{}: {:?}", digest.text.len(), digest.cut);
    let plans = part(&digest.text, 4);
    assert!((197..200).all(|n| plans.contains(&format!("> Plan {n}."))) && !plans.contains("Plan 196."), "{plans}");
    assert!(plans.contains("To-do 399") && !plans.contains("To-do 359:"));
    assert!(part(&digest.text, 6).contains("and 380 more") && part(&digest.text, 6).len() < 8_000);
    assert_eq!(digest.cut, ["The oldest 197 plans: the newest 3 are told.", "The first 360 to-dos."]);
}

/// The journal's own files, and the reply's excerpt as its writer keeps it.
#[test]
fn a_digest_reads_the_turns_from_the_journal() {
    let _home = crate::testkit::Home::with(&crate::testkit::HomeSpec::bare());
    let now = crate::clock::now_ms();
    let reply = format!("It streams. {}", "And more of the same. ".repeat(30));
    let turn = |session: &str| {
        let mut report = report("p1", now, now + 1_000, &reply);
        report.session = session.into();
        crate::journal::append(turns::started_event(session, None, &OpenTurn { id: "p1".into(), started_ms: now, ..OpenTurn::default() }, Some("Stream it")));
        crate::journal::append(turns::ended_event(None, &report));
    };
    // A day before, in that day's own file.
    let before = now - 86_400_000;
    let old = stamped(turns::started_event("s1", None, &OpenTurn { id: "p0".into(), ..OpenTurn::default() }, None), before);
    std::fs::create_dir_all(crate::paths::journal_dir()).unwrap();
    std::fs::write(crate::paths::journal_dir().join(format!("{}.jsonl", crate::day::iso((before / 86_400_000) as i64))), serde_json::to_string(&old).unwrap() + "\n").unwrap();
    turn("s1");
    turn("s1-of-another");
    let session: Session = serde_json::from_value(json!({"id": "s1", "project_id": "p", "worktree": "/w", "branch": "fix/csv", "title": "Fix", "agent": "claude", "created_at": before / 1000 - 60})).unwrap();
    let events = events_of(&session);
    assert_eq!(events.iter().map(|e| e.data["turn"].as_str().unwrap()).collect::<Vec<_>>(), ["p0", "p1", "p1"], "each once, in order: {events:?}");
    // The journal no longer has the day an old session was made: the days it has are read.
    let old = Session { created_at: now / 1000 - 40 * 86_400, ..session.clone() };
    assert_eq!(events_of(&old).len(), 3);
    let digest = build(&Input { events, ..Input::new(&session) });
    assert_eq!(digest.turn_reports, 1);
    in_order(&digest.text, &["Began: ", "> Stream it", "completed", "> It streams."]);
}

/// What it makes of real files, in numbers. `DIGEST_CLAUDE` and `DIGEST_CODEX` are transcripts,
/// `DIGEST_WORKTREE` a checkout; or `GLASSCODE_HOME` is a copy of a Glasscode folder (its
/// `state.json` and `journal/` are enough) and `DIGEST_SESSIONS=1` tells each of its sessions.
/// `cargo test -p glasscode_core real_sessions -- --ignored --nocapture`
#[test]
#[ignore]
fn real_sessions_fit() {
    let worktree = std::env::var("DIGEST_WORKTREE").map(PathBuf::from).unwrap_or_default();
    let mut inputs: Vec<Input> = [("DIGEST_CLAUDE", AgentKind::Claude), ("DIGEST_CODEX", AgentKind::Codex)].into_iter().filter_map(|(var, agent)| Some(input(agent, &worktree, Some(Path::new(&std::env::var(var).ok()?))))).collect();
    if std::env::var("DIGEST_SESSIONS").is_ok() {
        let state: Value = serde_json::from_slice(&std::fs::read(crate::paths::root().join("state.json")).unwrap()).unwrap();
        let sessions = state.get("sessions").or(state["data"].get("sessions")).cloned().unwrap_or_default();
        let sessions: Vec<Session> = serde_json::from_value(sessions).unwrap();
        inputs.extend(sessions.iter().map(|s| Input { events: events_of(s), ..Input::new(s) }));
    }
    for input in inputs {
        let started = std::time::Instant::now();
        let digest = build(&input);
        let turns = digest.text.matches("\n### Turn ").count();
        println!("{}: {} bytes in {:?}; {} messages, {turns} turns, {} reported; cut {:?}", input.agent.name(), digest.text.len(), started.elapsed(), digest.text.matches("\nMessage ").count(), digest.turn_reports, digest.cut);
        if let Ok(folder) = std::env::var("DIGEST_OUT") {
            std::fs::write(Path::new(&folder).join(format!("{}-{turns}.md", input.agent.name())), &digest.text).unwrap();
        }
        assert!(digest.text.len() <= DIGEST_BYTES || digest.cut.last().is_some_and(|c| c.contains("longer than")));
    }
}
