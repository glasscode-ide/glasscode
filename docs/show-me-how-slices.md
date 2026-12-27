# Show me how: the slices

| | |
|---|---|
| Design | `docs/show-me-how-design.md` (sections are cited as D6.4) |
| Branch | `glasscode/show-me-how`, off `main` at `0faa98a` |
| Worktree | `W:\personal-code\glasscode\wt\show-me-how` |
| Pull request | one draft into `main` after S10; never merged by an agent |
| Progress | the Status line of each slice below is the record |

## 1. To carry on from here

Read this file and the design. The first slice whose Status is not `done` is the next one.
A slice marked `in progress` has a branch `smh/<slice>`; look at its last commit and its notes before starting it again.
Nothing is pushed until the owner says so.

## 2. Who does what

- The orchestrator (Fable) briefs, merges, runs the checks on the integration branch, and writes each Status line.
- Each slice is built by one Opus 5.6 subagent in its own worktree `W:\personal-code\glasscode\wt\smh-<slice>` on branch `smh/<slice>`, cut from `glasscode/show-me-how`.
- Review of each slice: Gemini Neon through `agy --mode plan`, given the diff in its brief, and a second Opus reader. Both read against the design and this file.

## 3. The loop for every slice

1. **Brief.** The subagent gets the slice's section, the design sections it cites, and the rules of section 4.
2. **Build.** Code and tests in the slice's worktree. The subagent runs `cargo check -p glasscode -p glasscode_core` and the tests it added or touched, and commits on `smh/<slice>`.
3. **Merge.** The orchestrator merges `smh/<slice>` into `glasscode/show-me-how` as one commit.
4. **Regenerate, on the integration branch only.** `GLASSCODE_BLESS=1` for `help.golden.txt` when ops changed; the ops golden cases; `capabilities_baseline.txt` when controls changed.
5. **Check.** `cargo check -p glasscode -p glasscode_core`, `cargo test -p glasscode_core -- --test-threads=1`, `cargo test -p glasscode`. Compare with the baseline of section 6: only a failure that is new counts.
6. **Review.** The two reviewers read the merged diff. A finding that is a real defect goes back to step 2 as a fix commit; a matter of taste is noted and left.
7. **Screen**, for a slice with something to see: a copy of the app built from the branch, started with its own `GLASSCODE_HOME` (a folder in the scratchpad), driven with `W:\personal-code\glasscode\wt\gcui\gc-ui.ps1`, and stopped by its process id. Never by name: the owner's own app has the same name.
8. **Engine**, for a slice that touches the contract: the real engine with `--tts silent` and `--tts system`. No check spends the Gemini key.
9. **Record.** The slice's commit is amended into its final form, and its Status becomes `done` with one line on what was checked and what was not.

A slice that fails the same check three times stops the loop. Its Status says what failed, and the owner decides.

## 4. Rules for every slice

- No new crate, no change under `vendor/`, no change to the bundling scripts.
- Logic and its tests in `glasscode_core`; the app crate draws and wires.
- No git, file or process work on the main thread, in a draw, or in a click handler: start a task.
- Operating-system calls in `glasscode_core::sys`, the same function in `unix.rs` and `windows.rs`. macOS `cfg` branches are written, not left as `todo`.
- Every new control has its row in `capabilities.rs`; every new op its handler, inventory row and golden case; every new name under `~/.glasscode` its `LAYOUT` row and, unless a cache, its `DataRow`.
- No control without behaviour: a button is drawn only in the slice that makes it work.
- A meter, not a spinner, for a render; ask for a draw only when the shown progress changes.
- Labels are short sentences in sentence case, "…" on an item that opens something, operating-system words from `platform.rs`.
- Commit messages in the repo's style: `Show me how: <what>; <what>`.
- A line under "Unreleased" in `CHANGELOG.md` comes with S10, not before.

## 5. The order

```
S1 engine ─ S2 ops ─┬─ S3 CLI jobs ─ S4 key ─┬─ S6 make ─ S7 tab ─ S8 Films ─ S9 extras ─ S10 end to end
                    └─ S5 digest ────────────┘
```

Only S5 runs beside others: it touches `glasscode_core` files nothing else does.
S3, S4, S7 and S8 all change `capabilities.rs`, the baseline, the goldens and `shell.rs`, so they run one after another.

## 6. Baseline

Taken on the untouched branch on 2026-12-25, Windows 11:

- `cargo check -p glasscode -p glasscode_core`: passes, 16 warnings in the app crate, all there before.
- `cargo test -p glasscode_core -- --test-threads=1`: all pass. 1151 passed and 15 ignored in the library (10 minutes), and every integration test passes.
- `cargo test -p glasscode`: 389 passed, 2 ignored, none failed. So any failing test after a slice is that slice's.
- The real engine: v0.8.0, Node 22.20, the example storyboard. `check`, `lint`, `preview` and `render` all `ok`; 65 s film in 33 s with `--tts silent`, in 49 s with `--tts system`. The tag tarball's SHA-256 was `49cc941cb932ed603b913e167ec7508b0f7b02f16039812487c47a60b5ff8461`.

---

## S1. The engine, in core

Status: done (90c2bc8). Core tests pass; the real engine was fetched and filmed the example from Rust, silent and with the Windows voice, and a stopped render left no film. Not compiled for macOS. The review found five defects and four risks (ffmpeg under npm 12, a .cmd ffmpeg, stray processes after a stop, a stop ignored during another fetch, ffmpeg-static not pinned, lint without --cwd, progress one step late): fixed in the commit that follows S5.

**Design:** D5, D6.3, D6.10, D7.

**Files:** new `crates/glasscode_core/src/video/mod.rs`, `video/engine.rs`, `video/proc.rs`; `paths.rs` (`LAYOUT`: `show-me-how` as Authority, `videos`), `store.rs` (`DataRow`s); a stand-in engine script under `script/test-agents/`.

**Steps**
1. `engine::node(env)`: find `node`, read its version, answer `Ready(path, version)`, `TooOld(version)` or `Missing`.
2. `engine::PIN`: tag, tarball URL, SHA-256. `engine::state(root)` reads the stamp file.
3. `engine::fetch(root, env, progress)`: download with `update::agent()`, check with `update::sha256_file`, unpack with the system `tar` into `engine.part`, `npm ci --omit=dev` as `node <npm-cli.js>` (found beside `node`), write the stamp, rename. A failed step leaves nothing half-made.
4. `engine::ffmpeg(root, env)`: the PATH's ffmpeg when `-encoders` lists libx264, else the fetched one, else `Needs`. `engine::fetch_ffmpeg` installs `ffmpeg-static` under `show-me-how/ffmpeg/`.
5. `proc::run(spec, on_line)`: no shell, cleared environment rebuilt from the login environment without the three key names, plus `FFMPEG_PATH` and the one key when given; stdout collected, stderr read as it comes and split on `\r` and `\n`; `end()` uses `sys::end_tree`. Modelled on `runtime::driver::Proc`.
6. Typed calls for the contract: `check`, `catalog`, `lint`, `preview`, `render`, `slug`, `work_start`, `work_clean`, each parsing the one JSON line into a struct, with `--tts` always passed.

**Tests:** version parsing and the three node answers; a checksum that does not match removes the file and runs nothing; every reply's parsing from recorded lines, the failure line and the exit-2 case included; progress `NN%` reaches the callback; `end()` stops a stand-in that sleeps; the environment handed over has no key the caller did not give.

**Engine check:** `fetch` into a scratch `GLASSCODE_HOME`, then `check`, `lint`, `preview`, `render --draft` of the example, silent and system.

## S2. The ops and the films

Status: done. Core 1214 passed, app 392 passed, none failed; the whole render ran with the real engine. The app's handlers ran in the app from S7 on. Not compiled for macOS.

**Design:** D6.6, D6.4 (the guide), D6.7 (the draft copy).

**Files:** new `crates/glasscode_core/src/ops/table_video.rs`, `video/films.rs`, `video/guide.rs`; `ops/mod.rs`, `ops/spec.rs` (`OpGroup::Video`), `ops/help.rs` (`V2_GROUPS`), `ops/job.rs` (`CANCELLABLE`), `ops/world.rs` (the storyboard path), `mcp.rs` (`LONG`), `gate/defaults.rs` (the row, `all_groups`), `gate/mod.rs` (`group_key`), `control.rs` (`SWITCHES`: `--draft`, `--folder`, `--open`, `--detach`); new `crates/glasscode/src/video_ops.rs` chained in `op_plan`; `capabilities.rs`; goldens.

**Steps**
1. `films`: the index (read, add, replace, delete, list with filters), ids, file names, the chapter group. Written off the main thread, whole-file replace through a `.part`.
2. The ops `video.check`, `guide`, `lint`, `preview`, `render`, `list`, `open`, `delete`, with the effects of D6.6. `video.make` is declared here and answers "not yet" until S6, so that the table and goldens change once.
3. The path rule: a storyboard under `.show-me-how/` of the caller's worktree, links refused.
4. `render`: one at a time (a queue of one in the workspace), the job's steps from the engine's progress, cancel through `proc::end`, the half-written film removed, the picture drawn with `preview --at`, the draft copy for a pull request's film over 10 MB, the index line, then the "ready" event that S7 and S8 show. Until S4 the voice is this computer's.
5. The gate row: allowed in every cell; `video.make` in `SessionStart`; `video.delete` `human_only`.
6. `guide`: the steps of D6.4 as a constant, then the three reference files and the catalog from the fetched engine.

**Tests:** every op has a handler and an inventory row; the golden cases; the path rule (inside, outside, `..`, a link); a second render waits; cancel leaves no file; the index survives a damaged file by keeping it aside and starting empty.

**Engine check:** from a shell tab of the check copy, in a worktree with the example storyboard: `glasscode video check`, `lint`, `preview`, `render`, `list`, `open`.

## S3. Long jobs from the command line

Status: done (df8f6d3), with the fixes from the review of S1 before it (aed9710). Core 1241 passed, app 395, CLI 8, none failed. Tried against a stand-in app on the real named pipe, and Ctrl-C by hand; in S10 real agents used `--detach` and `glasscode wait` against the running app. The Unix code is not compiled.

**Design:** D6.6, "The CLI and long jobs".

**Files:** `crates/glasscode_core/src/cli.rs`, `control.rs`, `crates/glasscode/src/control_ui.rs`; `crates/glasscode_cli` if it parses flags itself.

**Steps**
1. A typed command for an op in `LONG` sets `detach` and then runs the existing `wait_running` loop: changed progress on stderr, the result on stdout, the op's exit code.
2. `--detach` prints the "Started (#n)" reply and returns.
3. An op that ran after an approval card gets a `Job` and its entry in `control.running`, so `wait` and `cancel` work for it, and the caller's wait does not end at 110 s once the card is answered.

**Tests:** the request carries `detach` for a `LONG` op and not for others; the approval path registers a job; `wait` on it answers "running" and then the result. `project.import` and `worktree.new` keep their replies.

**Screen:** `glasscode video render` in a shell tab prints progress and can be cancelled from a second tab.

## S4. The key and the voice

Status: done. Core 1278 passed, app 399, CLI 8, none failed. In S10 the card was looked at on Windows, in the dark theme and without a key. Not checked: the check of a key ran only against a stand-in on this computer and never against Google, and no film was read by Gemini. No new code for Unix, and nothing compiled there. Narrator, length, captions, music and "storyboard first" were only saved and shown here: S6 and S7 read the first four, S9 the last.

**Design:** D6.5.

**Files:** new `crates/glasscode_core/src/video/voice.rs`; `settings.rs` (the secret and the defaults), `portability.rs` (`KEYCHAIN`), `crates/glasscode/src/settings_ui.rs` (`CardId::ShowMeHow`), new `crates/glasscode/src/video_settings.rs`, `capabilities.rs`.

**Steps**
1. `voice::key()`, `save_key`, `forget_key` on `core::keychain`, after `linear.rs`. `voice::probe(key)`: one small request to Gemini that proves the key, off the main thread.
2. The settings: default voice, narrator, length, captions, music, "storyboard first".
3. The card: the two steps, the masked field, saved / not set / looking, Remove. It asks the keychain once when the section opens, never in a draw.
4. `voice::choose(project, asked, has_key)`: Gemini only with a key and never for a `local_only` project; the reason comes back as words for the tab.
5. `render` and `preview` take the voice from this; a narrator failure maps to "could not record: <why>" with the offer of this computer's voice.

**Tests:** `choose` in every combination; the key never appears in a reply, a log line or `settings get`; the engine environment holds the key only when the voice is Gemini; uninstall names the service.

**Screen:** the card in Settings, paste, saved, remove. A real key is the owner's to paste; until then the check uses a refused key and this computer's voice.

## S5. The digest of a session

Status: done. 19 digest and 12 git tests pass; on real transcripts (one over 100 MB) a digest takes 1 to 4 s and stays within 60 KB. It reads the transcript through the Chat parser, not `transcript::read`, which loses plans, to-dos and messages sent mid-turn. Found and left alone: `journal::query` returns events more than once over several days.

**Design:** D6.8.

**Files:** new `crates/glasscode_core/src/video/digest.rs`; `git.rs` (a diff and a log from a base commit to the work tree, bounded).

**Steps**
1. Page the whole transcript with `transcript::read` cursors, for Claude and for Codex.
2. Gather turn reports for the session from the journal (`turns`), and the closing reply of each turn from the transcript.
3. The base: the first `turn.started` head, else the merge base with `git::default_branch`.
4. Assemble the seven parts in order, scrub with `words::scrub`, mark as data, bound at about 60 KB by the cutting rule, and name what was cut.
5. `since`: limit parts 2 to 5 to after a moment.

**Tests:** fixtures of a Claude and a Codex transcript; a transcript larger than the old 6 MB window keeps its first messages; no turn reports falls back and says so; a secret in a message is scrubbed; the bound holds and the person's messages are never cut; `since` drops earlier turns; two sessions in one worktree produce the note.

## S6. Making a film

Status: done. Core 1290 passed, app 402, CLI 8, none failed. With the real engine and this computer's voice, a test went from an empty Glasscode folder to the brief, a film and a clean folder; the storyboard was the engine's example. Since then S10 had Claude and Codex write films through `video make` in the app. The code for the server (`glasscoded`) does not build on Windows, so its one changed line is not compiled, and nothing was compiled for macOS. The reply gives the session's id and the storyboard, not the film's id, which does not exist before the first render.

**Design:** D6.4, D6.6 (`video make`).

**Files:** `crates/glasscode_core/src/model.rs` (the film field of a `Session`), `git.rs` (`checkout_video`, the twin of `checkout_review`), `cli.rs` (the second skill in `write_plugin`, `SKILL_V2`, `CODEX_INSTRUCTIONS_V2`), new `crates/glasscode/src/video_make.rs`, `video_ops.rs`.

**Steps**
1. `video_make::start(request)`, in the background: first use if needed (S1), the worktree by subject, the slug, `work_start`, the brief (digest, pull request facts, topic, or branch facts), `git::exclude`.
2. The session: same agent and account as the source unless asked; the film field; the first prompt of D6.4; quarantine carried over before the terminal starts.
3. `video.make` wired to it, with `--since last-seen` accepted and answered "not yet" until S9. Its reply is the session's id and the film's storyboard.
4. The skill for Claude and the line for Codex. The test that parses every backticked `glasscode …` in the skill text must pass.
5. Cleaning: `work_clean` when the film is deleted, its session closed, or its worktree removed.

**Tests:** the prompt names the brief and holds none of it; each subject picks its worktree; a quarantined source gives a quarantined film session; a stranger's pull request is quarantined; `checkout_video` cannot push; the session field survives save and load.

**Screen and engine:** `glasscode video make --session <a real session>` in the check copy, with Claude and with Codex, through to a film with this computer's voice.

## S7. The tab

Status: done. Core 1320 passed, app 409, CLI 8, none failed. With a stand-in for `claude` (no model), the app made a real film from the row's "…" menu: the engine drew it and this computer's voice read it, and "Change something" then replaced it. Each state was looked at on Windows in the dark theme, and some also in light, in high contrast, at 130% and in a narrow window. Since then S10 had a real agent write films from the tab. Not checked: no real pull request was filmed from its buttons, and Gemini has read nothing. Not compiled for macOS. The tick box for "storyboard first" came with S9. The Films page, the notification and the ready strip are S8's.

**Design:** D6.1, D6.3 (first-use states), D6.7 (the tab's part).

**Files:** `crates/glasscode/src/shell.rs` (`CenterTab::Video`), `session_view.rs` (`tab_list`, `front_tab`, `sync_tabs`, `select_tab`, `close_tab`, `render_center`, `render_tab_strip`, the header "…" item), `worktree_dialog.rs` (the row "…" item, `RowMenu.session`), `palette_ui.rs` (the command and the typed row), `prs_view.rs` and `github_ui.rs` (▶ and "Explain with a video"), `ops_v2.rs` (the front tab), new `video_tab.rs`, `icons.rs` (a film icon), `capabilities.rs`.

**Steps**
1. The tab kind and its per-worktree model: fields, the film in hand, its state.
2. The form: the Explain pills by context, the text area, the four lengths, narrator, voice, agent, the tick box, Make.
3. The states below the line: setting up (Node.js, engine, ffmpeg, key card), writing, the contact sheet as a picture from disk, recording and rendering with `ui::meter`, ready with its picture and actions, failed with the reason and the offer.
4. "Change something" through `queue_delivery`. "See it working" selects the film session.
5. The six ways in of D6.1. The pull request ones start at once with the defaults.
6. A `GLASSCODE_DEBUG_OPEN=video` hook that opens the tab in each state.

**Tests:** the pills for each context; the tab is listed, selected and closed like a file tab and hides the Chat/Terminal control; the state machine from events; the capabilities tests.

**Screen:** each state through the debug hook, then a real film from the session's "…" menu.

## S8. The Films page and "ready"

Status: done. Core 1330 passed, app 410, CLI 8, none failed. With the stand-in for `claude` of S7 (no model), real films read by this computer's voice went all the way on Windows: their progress on the page, the popup, its Open, the strip over both sessions, the ✕ that held after a restart, Play (it opened the system's player), Show in folder (Explorer with the film selected), Search, Open its session and Delete…. The made-up states were looked at in the dark theme, and the page also in light, in high contrast at 130% and in a narrow window. Not checked: Save a copy… and the copy actions from the page, a popup held by the quiet hours, and the film of a real pull request on its tab (a made-up one was). Not compiled for macOS. S9 groups the chapters of a walkthrough, which stood as cards of their own here.

**Design:** D6.2, D6.7.

**Files:** `crates/glasscode/src/shell.rs` (`View::Films`, `RAIL_VIEWS`, `go`, `render_main`), new `films_view.rs` (after `prs_view.rs`), `session_view.rs` (the strip in `top`), `notify_ui.rs` (a popup that plays a film), `github_ui.rs` (the film in the Pull request tab), `palette_ui.rs` ("Go to Films"), `capabilities.rs` (`VIEWS`, `view_name`), every `match` on `View`.

**Steps**
1. The view: the grid of cards from the index, search, the project filter, films in progress with Cancel, the empty page.
2. A card's actions; Delete… asks first.
3. The strip in the source and the film session; dismissing is remembered per film.
4. The popup, with Open playing the film; quiet hours as for any popup.
5. The film on the Pull request tab.

**Tests:** the list's order and filters; a film whose file is gone shows as missing with only Delete; the strip appears once and stays dismissed; the capabilities tests.

**Screen:** the page empty, with films, with one rendering; the strip; the popup.

## S9. The three extras

Status: done. Core 1351 passed, app 412, CLI 8, none failed. With the stand-in for `claude` of S7 (no model), the real engine and this computer's voice, all three went all the way on Windows: the strip over a session with turns from the days before and the film it started; a storyboard that waited, was changed twice (as the op's answer, and as a message once the turn was over), was recorded and was stopped; and a walkthrough of three chapters in the tab, on the Films page, in the strip and in its one toast. The turns in that journal were made up. The states were looked at in the dark theme, and the strip, the tab and the Films page also in light in a narrow window. Since then S10 had real Claude end its turn at a waiting storyboard. Not checked: no real agent has made a walkthrough, so none has judged when to split one; none has made a Catch me up film; no chapter was near 300 seconds; Gemini has read nothing; an app closed while a storyboard waits. Not compiled for macOS.

**Design:** D6.9.

**Steps**
1. **Catch me up.** Record when each session was last shown (saved with the session). The strip when a day or more has passed and turns finished since. `--since last-seen`.
2. **Storyboard first.** `render` waits on the person when the tick is on: the sheet and "Record and render" in the tab; text ends the op with the person's words. The guide gains the sentence that tells the agent what that reply means.
3. **Walkthrough chapters.** The guide's rule for when to split and how to name; the index's chapter group; one card with chapters on the Films page; the tab shows "chapter 2 of 3".

**Tests:** last-shown is written on show and not on a background tick; the strip's rule; the waiting render's three ends (render, change, cancel); chapters group and sort.

**Screen:** each of the three.

## S10. End to end

Status: checked and written, not finished: the last review of the whole branch (step 4), the pull request (step 5) and a film read by Gemini are open. Core 1361 passed, app 420, CLI 8, none failed. On Windows 11, in a check copy with a new `GLASSCODE_HOME`, with the real `claude` 2.1.358 and `codex` 0.172.0, the real engine and this computer's voice, films of about 30 seconds were made: of a Claude session, from nothing (engine and ffmpeg fetched), through to Play; of a topic, by Codex; of a topic with the storyboard first, where Claude ended its turn at the waiting storyboard, changed it when asked, and it was recorded; of a merged pull request in a public repository, with nothing changed on GitHub; and of a session asked for in plain words inside it, then changed from the tab. A stop in mid-render left no film. With Node.js off the PATH the tab says so. `glasscode video make` from an outside terminal waits for the person's OK. Found and fixed: a message Glasscode typed into Claude stayed unsent on Windows, so "Change something" did nothing; an agent sat in `glasscode wait` while the storyboard waited for the person; a Codex session that asks before it starts looked idle; Claude took another video skill for a request in plain words; Codex's shell cut the guide short. Not checked: a film of a session written by Codex (it stopped at Codex's own trust and hooks questions), a Walkthrough and Catch me up with a real agent, the ▶ and "Explain with a video" buttons on a real pull request, any film read by Gemini, macOS, Linux and server sessions.

**Needs from the owner:** a Gemini key pasted into the card, for one narrated film. Without it this slice is checked with this computer's voice only, and says so.

**Steps**
1. In the check copy, with a fresh `GLASSCODE_HOME`: first use from nothing; a film of a real session with Claude and one with Codex; a film of a real pull request; a topic; a Walkthrough; Catch me up; cancel mid-render; Node.js taken off the PATH.
2. The same film asked for in plain words inside a session, and from an outside terminal.
3. `CHANGELOG.md`, a guide page `docs/show-me-how.md`, the paths and data tables in `docs/manager-v2-design.md`, the row in `docs/README.md`.
4. A last review of the whole branch diff by both reviewers.
5. The draft pull request into `main`, with the repo's template: what changes, how it was checked, and plainly what was not (macOS, server sessions).
