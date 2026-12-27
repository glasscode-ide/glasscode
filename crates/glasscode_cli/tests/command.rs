//! The console program as a person or an agent runs it.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use glasscode_core::control::{Reply, Request, code};
use glasscode_core::ops::job::Progress;
use glasscode_core::sys;

/// A channel nobody else uses: a socket in the test's folder, or a pipe named after it.
fn channel(home: &tempfile::TempDir) -> PathBuf {
    if cfg!(windows) {
        let name = home.path().file_name().unwrap().to_string_lossy().into_owned();
        PathBuf::from(format!(r"\\.\pipe\glasscode-cli-test-{name}"))
    } else {
        home.path().join("control.sock")
    }
}

/// `glasscode-cli` with a Glasscode folder and a channel of its own, outside any session.
fn glasscode(home: &tempfile::TempDir, args: &[&str]) -> Command {
    let mut command = sys::command(env!("CARGO_BIN_EXE_glasscode-cli"));
    command.args(args).env("GLASSCODE_HOME", home.path()).env("GLASSCODE_CONTROL_SOCKET", channel(home)).stdin(Stdio::null());
    for name in ["GLASSCODE_CLI_FILES", "GLASSCODE_WORKTREE", "GLASSCODE_SESSION_ID", "GLASSCODE_SESSION_SIG"] {
        command.env_remove(name);
    }
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn help_lists_the_commands() {
    let home = tempfile::tempdir().unwrap();
    let Output { status, stdout, .. } = glasscode(&home, &["help"]).output().unwrap();
    assert_eq!(status.code(), Some(code::OK));
    assert!(text(&stdout).contains("board add"), "{}", text(&stdout));
}

#[test]
fn without_the_app_it_exits_with_3() {
    let home = tempfile::tempdir().unwrap();
    let Output { status, stderr, .. } = glasscode(&home, &["board"]).output().unwrap();
    assert_eq!(status.code(), Some(code::NOT_RUNNING), "{}", text(&stderr));
    assert!(text(&stderr).contains("Glasscode is not running"), "{}", text(&stderr));
}

/// Run the program with `input` on stdin, as Claude Code runs a hook or the status line.
fn with_input(mut command: Command, input: &str) -> Output {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn hook_adds_one_line_per_event_without_the_app() {
    let home = tempfile::tempdir().unwrap();
    let events = home.path().join("events").join("s1.jsonl");
    for input in [r#"{"a":1}"#, r#"{"hook_event_name":"Stop"}"#] {
        let mut command = glasscode(&home, &["hook"]);
        command.env("GLASSCODE_EVENTS", &events);
        let Output { status, stdout, stderr } = with_input(command, input);
        assert_eq!(status.code(), Some(code::OK), "{}", text(&stderr));
        // Claude Code would add anything printed to the conversation.
        assert!(stdout.is_empty(), "{}", text(&stdout));
    }
    assert_eq!(std::fs::read_to_string(&events).unwrap(), "{\"a\":1}\n{\"hook_event_name\":\"Stop\"}\n");
}

#[test]
fn statusline_keeps_the_limits_and_prints_nothing_without_ones_own() {
    let home = tempfile::tempdir().unwrap();
    let limits = home.path().join("usage").join("limits").join("s1.json");
    let input = r#"{"rate_limits":{"five_hour":{"used_percentage":12}}}"#;
    let mut command = glasscode(&home, &["statusline"]);
    command.env("GLASSCODE_LIMITS", &limits).env_remove("GLASSCODE_STATUSLINE");
    let Output { status, stdout, stderr } = with_input(command, input);
    assert_eq!(status.code(), Some(code::OK), "{}", text(&stderr));
    assert!(stdout.is_empty(), "{}", text(&stdout));
    assert_eq!(std::fs::read_to_string(&limits).unwrap(), input);
}

#[test]
fn a_command_reaches_the_app_and_prints_its_answer() {
    let home = tempfile::tempdir().unwrap();
    let listener = sys::control::listen(&channel(&home)).unwrap();
    let child = glasscode(&home, &["board", "--json"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    // The app's side: one request line in, one answer line out.
    let stream = listener.accept().unwrap();
    assert_eq!(stream.peer_pid(), Some(pid));
    let mut line = String::new();
    BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
    let request: Request = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(request.args, ["board"]);
    let reply = Reply::ok("1 task", serde_json::json!({ "tasks": [{ "title": "Test from Windows" }] }));
    let mut out = stream;
    writeln!(out, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
    drop(out);
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    assert_eq!(status.code(), Some(code::OK), "{}", text(&stderr));
    let printed: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(printed["tasks"][0]["title"], "Test from Windows");
}

/// The app's side of one call: its request line, answered with `replies`.
fn answer(listener: &sys::control::Listener, replies: &[Reply]) -> Request {
    let mut stream = listener.accept().unwrap();
    let mut line = String::new();
    BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
    for reply in replies {
        writeln!(stream, "{}", serde_json::to_string(reply).unwrap()).unwrap();
    }
    serde_json::from_str(line.trim()).unwrap()
}

fn started() -> Reply {
    Reply::ok("Started (#5): make a film. `wait 5` gets the result, and `cancel 5` stops it.", serde_json::json!({ "status": "started", "id": 5, "cancellable": true }))
}

fn at(percent: u32) -> Reply {
    let progress = Progress { step: 2, of: 3, text: format!("drawing the film, {percent}%") };
    Reply::ok("Still running (#5)", serde_json::json!({ "status": "running", "id": 5, "what": "make a film", "progress": progress, "cancelling": false, "cancellable": true }))
}

#[test]
fn a_long_command_says_how_far_it_got_and_ends_with_the_answer() {
    let home = tempfile::tempdir().unwrap();
    let listener = sys::control::listen(&channel(&home)).unwrap();
    let run = |args: &[&str]| glasscode(&home, args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let render = ["video", "render", "storyboard.json"];
    // The person is asked first, and the op runs once they allowed it.
    let child = run(&render);
    let request = answer(&listener, &[Reply::Waiting { approval: 5, summary: "Make a film?".into() }, started()]);
    assert!(request.detach);
    assert_eq!(request.args, render);
    for reply in [at(3), at(3), at(40), Reply::fail(code::FAILED, "The film was not made.")] {
        let request = answer(&listener, &[reply]);
        assert_eq!((request.args, request.detach), (vec!["wait".to_string(), "5".to_string()], false));
    }
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    let said = "Waiting for you to allow this in Glasscode (#5): Make a film?\nStarted (#5): make a film. `wait 5` gets the result, and `cancel 5` stops it.\nstep 2 of 3: drawing the film, 3%\nstep 2 of 3: drawing the film, 40%\nThe film was not made.\n";
    assert_eq!((status.code(), text(&stdout), text(&stderr)), (Some(code::FAILED), String::new(), said.to_string()));

    // With `--detach` that answer is all.
    let child = run(&["video", "render", "storyboard.json", "--detach"]);
    let request = answer(&listener, &[started()]);
    assert_eq!((request.args, request.detach), (render.map(String::from).to_vec(), true));
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    assert_eq!((status.code(), text(&stdout), text(&stderr)), (Some(code::OK), "Started (#5): make a film. `wait 5` gets the result, and `cancel 5` stops it.\n".to_string(), String::new()));
}

/// An app that answers a command only when it is done: the person allowed it, and it still runs
/// when the time to wait for them is up.
#[test]
fn a_command_that_was_allowed_does_not_wait_for_the_person() {
    let home = tempfile::tempdir().unwrap();
    let listener = sys::control::listen(&channel(&home)).unwrap();
    let child = glasscode(&home, &["worktree", "remove", "feat-x", "--timeout", "1"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut asked = listener.accept().unwrap();
    let mut line = String::new();
    BufReader::new(asked.try_clone().unwrap()).read_line(&mut line).unwrap();
    writeln!(asked, "{}", serde_json::to_string(&Reply::Waiting { approval: 5, summary: "Remove it?".into() }).unwrap()).unwrap();
    answer(&listener, &[at(3)]);
    answer(&listener, &[Reply::ok("Removed feat-x", serde_json::Value::Null)]);
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    drop(asked);
    assert_eq!((status.code(), text(&stdout)), (Some(code::OK), "Removed feat-x\n".to_string()), "{}", text(&stderr));
    assert!(!text(&stderr).contains("Still waiting"), "{}", text(&stderr));
}

#[test]
fn only_a_long_command_can_be_detached() {
    let home = tempfile::tempdir().unwrap();
    let Output { status, stdout, stderr } = glasscode(&home, &["board", "--detach"]).output().unwrap();
    assert_eq!((status.code(), stdout.is_empty()), (Some(code::USAGE), true));
    assert_eq!(text(&stderr), "--detach is only for a command that can take minutes, such as `glasscode video render`.\n");
}

/// Windows has no way to send Ctrl-C to one program, so it is tried by hand there.
#[cfg(unix)]
#[test]
fn ctrl_c_leaves_a_long_command_running() {
    let home = tempfile::tempdir().unwrap();
    let listener = sys::control::listen(&channel(&home)).unwrap();
    let child = glasscode(&home, &["video", "render", "storyboard.json"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    answer(&listener, &[started()]);
    answer(&listener, &[at(3)]);
    assert!(sys::command("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
    let Output { status, stderr, .. } = child.wait_with_output().unwrap();
    assert_eq!(status.code(), Some(code::WAITING), "{}", text(&stderr));
    assert!(text(&stderr).ends_with("It goes on in Glasscode (#5). `glasscode wait 5` gets the result, and `glasscode cancel 5` stops it.\n"), "{}", text(&stderr));
}
