# Show me how: a narrated cartoon of a session, a pull request or a topic

| | |
|---|---|
| Status | Design, approved in outline by the owner on 2026-12-25. Not built. |
| Plan | `docs/show-me-how-slices.md` |
| Base | `main` at `0faa98a` |
| Engine | [show-me-how](https://github.com/ShahriarBijoy/show-me-how) `v0.8.0` (MIT), unchanged |

## 1. Intent

At any moment the person can ask Glasscode to show them how something works or what happened:
what a session did, what a pull request changes, or any topic in the code.
They get a cartoon, from half a minute to five minutes long, in which a mascot acts the idea out and a narrator tells it.

Today this is the show-me-how plugin for Claude Code and Codex.
Here it is a feature of Glasscode with a place of its own: a tab to make a film, a page that keeps the films, and commands for the terminal and for agents.
It works on Windows and on macOS, for Claude and for Codex sessions, and nobody installs a plugin.

Who it is for: the person coming back to a session after three days, the reviewer with ten minutes, the teammate who joins next week, and anyone who takes in a picture faster than a page.

## 2. Goals, non-goals, anti-goals

**Goals**

1. From any session, one menu item opens a tab where the person says what to explain, picks a length, and gets a film.
2. "What did this session do" works for a session that is busy, idle, closed or very long, without touching that session.
3. Every film ever made is found again on one page, whatever happened to its session.
4. The same from the command line, for a person and for an agent.
5. Nothing to install by hand except Node.js, and Glasscode says so plainly when it is missing.
6. The agent never sees the narrator's key.
7. Glasscode talks to the engine through one narrow contract (section 5), so the engine can later be replaced by a Rust one.

**Non-goals for this version**

- Playing the video inside Glasscode's window. It opens in the system's player.
- The plugin's comics (`explain`, `write-doc`, `pr-review`) and its image-model backends.
- The Linux server (`glasscoded`), server sessions, and the glasses app.
- A port of the engine to Rust, and bundling Node.js, ffmpeg or the engine in the installer.

**Anti-goals** (the feature has failed if any of these is true, even when films come out)

- The app is slower, larger at rest, or slower to start. No engine process exists unless a film is being made, and a render redraws the window only when its progress changes.
- A film session asks the person to approve `node`, `npm` or `glasscode video` commands on their own project.
- Any GPL or LGPL file is in Glasscode's bundle.
- A film says something about the code that is not true. A joke may exaggerate a feeling, never a behaviour, a number or a name.
- The original session is changed, slowed or filled up because a film was made about it.

## 3. Constraints found in the code

- No Node.js, ffmpeg, webview or video playback in Glasscode. Chat shows pictures; GPUI's `img()` takes a file path.
- External programs start from a background task, never in a click handler or a draw (`docs/architecture.md`).
- Operating-system calls live in `glasscode_core::sys`, the same function in `unix.rs` and `windows.rs`. macOS keeps behaving as it does.
- Claude sessions get Glasscode's plugin through `--plugin-dir`, with `Bash(glasscode:*)` allowed. Codex sessions get instruction text.
- With session profiles on, a session writes only inside its worktree and cannot read `~/.claude`, `~/.codex` or most of `~/.glasscode`. So the app runs the engine, and whatever an agent must read is put in its worktree.
- A centre tab exists only while a session of its worktree is on screen and is not kept over a restart (`shell.rs` `CenterTab`, `session_view.rs` `sync_tabs`).
- The sidebar "…" menu belongs to a worktree; the session header's "…" menu has the session.
- A long op has progress and cancel only when it runs detached, and today only the MCP server detaches (`mcp.rs` `LONG`). A typed `glasscode` command blocks silently.
- A session started by anyone but the person is marked Automation for life, and falls in the gate's automation column (`control_mark_driven`, `gate/mod.rs` `decide`).
- New entries under `~/.glasscode` need a `LAYOUT` row; new controls need rows in `capabilities.rs`; new ops need goldens. No new crate and no change in `vendor/`.

## 4. Approaches

### 4.1 The engine

- **A. Fetch the existing Node engine on first use (chosen by the owner).** All of show-me-how is reused and there is one codebase. It needs Node.js 20.9 or newer and a first-use download. A process that exists only while a film renders costs the app nothing at rest.
- **B. Port the engine to Rust.** Nothing to fetch, but a rewrite of about 400 KB of drawing, puppet, audio and timeline code while the engine is at 0.8, new crates, and still an H.264 encoder to find.
- **C. Bundle Node.js, the engine and ffmpeg.** Works offline, but puts GPL and LGPL files in the bundle and a running `node.exe` in the folder the Windows self-update overwrites.

Tried on 2026-12-25 on Windows 11 with Node 22: v0.8.0 fetched, `npm ci` ran, and the example storyboard rendered to a 65-second film in 33 s without a voice and in 49 s with the Windows voice.

### 4.2 Where it lives

- **A. A tab beside the session, plus a Films page in the rail (chosen by the owner).** The tab keeps the session, its diff and its files in sight while the film is made; the page keeps films after the tab is gone.
- **B. A rail page only.** Making a film about a session would take the person away from that session.
- **C. A fifth tab in the right panel.** It is 300 to 760 px wide, wraps, and can be hidden.
- **D. A dialog.** The wrong place to wait minutes for a render, and nowhere to look at a contact sheet.

### 4.3 Who writes a film about a session

- **A. A fresh session in the same worktree, reading a digest Glasscode writes (chosen).** It leaves the original alone, works when the original is busy, closed or stuck at a menu, works the same for Claude and Codex, and costs a small, bounded context. Hand off's "New tab" already starts a session this way.
- **B. The same session.** It has the reasons in its context, but the storyboard work is added to a context that may already hold 300k tokens, a message sent mid-task is mixed into the work, and a closed session cannot be asked.
- **C. A headless run.** It has no tools, so it cannot lint, look at the contact sheet and fix it, which is where the engine's quality comes from.

## 5. The contract between Glasscode and the engine

Glasscode knows the engine only as what this section lists.
Each command of `scripts/video.mjs` prints one JSON line (`catalog` prints text); success is the `ok` field and a failure carries `stderr` in that line. An unknown command exits 2 with no JSON, which is a failure too.

| Command | Out |
|---|---|
| `check --cwd DIR` | `ok`, `ffmpeg`, `install`, `voice`, `backend`, `needsKey` |
| `catalog` | text: every act, prop, mood and sound |
| `lint --storyboard S --cwd DIR` | `ok`, `errors`, `warnings` (a letter the repo's font does not have is one) |
| `preview --storyboard S --scratch DIR --out sheet.png [--at t,t] --cwd DIR` | the contact sheet, `seconds`, `times`, `notes` |
| `render --storyboard S --scratch DIR --out film.mp4 [--draft] --cwd DIR` | `ok`, `out`, `seconds`, `bytes`, `notes`, `warnings`, `failed`, `estimatedUsd`; progress as `NN% ` on stderr, separated by carriage returns |

- `check`, `lint`, `preview` and `render` take `--tts gemini-api|system|silent`. The app passes it on every call.
- The engine looks for ffmpeg in `FFMPEG_PATH` first. The app always sets it (6.3).
- `--storyboard`, `--scratch` and the contact sheet's `--out` are in a folder of the app's own (6.10), never in a worktree. `--cwd` is only where the engine reads `show-me-how.md` (6.5).
- `scripts/work.mjs start|clean`, `scripts/slug.mjs`, and the files `skills/video/references/comedy.md`, `storyboard.md` and `example.storyboard.json` belong to the contract as well.
- A storyboard's `length` is 10 to 300 seconds.

## 6. How it works

### 6.1 The tab

The tab shows one thing at a time: the form, the film in hand, or the film. Each has one filled button.

```
[✳ hometask] [▶ Show me how ×]  +
┌──────────────────────────────────────────────────────────┐
│ What should the film explain?                            │
│ ┌──────────────────────────────────────────────────────┐ │
│ │ This session ▾                                       │ │
│ │ what did we change in the checker, and why?          │ │
│ │──────────────────────────────────────────────────────│ │
│ │ Standard ▾ Sarcastic ▾ Gemini ▾ Claude ▾             │ │
│ │                        ☐ Storyboard first [Make film]│ │
│ └──────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────┘
┌──────────────────────────────────────────────────────────┐
│ Film: the cache that lied                                │
│ This session · Standard · Claude                         │
│ Here is the storyboard. Nothing is recorded until …      │
│ [picture] [picture] [picture]                            │
│ [picture] [picture] [picture]                            │
│──────────────────────────────────────────────────────────│
│ Change something…                                    (↑) │
│ Stop   See its session               [Record and render] │
└──────────────────────────────────────────────────────────┘
┌──────────────────────────────────────────────────────────┐
│ The cache that lied                           + New film │
│ This session · 1:07 · 3.1 MB · Today                     │
│ [the film's picture, as wide as the column]              │
│ [▶ Play]  folder  copy  save  …                          │
│ Change something…                                    (↑) │
└──────────────────────────────────────────────────────────┘
```

- A new kind of centre tab, `CenterTab::Video`, modelled on the file tab. One per worktree; opening it again brings it to the front. It stands beside the sessions of its worktree. A worktree without a session shows it alone in the centre, and the sidebar and the right panel stay on the session that was there.
- **Explain.** "What I missed (5 turns)" stands beside it while there is something to catch up with (6.9). "This session" is the session the tab was opened from; it is hidden when the tab was opened from a worktree without one, where "This branch" takes its place. "This pull request" shows when the worktree has one. "A topic" is always there. The text field is optional for a session or a pull request, and narrows the film when filled. A session that is a plain shell has no agent to explain, so its film is about the branch.
- **Length.** As long as it needs (the default), Quick 30 s, Standard 60 s, Long 120 s, Walkthrough up to 300 s. The first has no number: the agent plans the lesson and then sets the storyboard's `length` itself, up to 300 s. That one and a Walkthrough become chapters when 300 s are not enough (6.9). The default is saved as `film_length`, and only once someone chose one. The older `length` was written with every save, chosen or not, so an old "standard" counts as no choice, and the other old lengths stay.
- **Narrator** is the engine's tone: sarcastic, documentary, noir, hype, corporate, bedtime, plain.
- **Agent** shows when more than one agent has an account.
- **Make film** starts the film session (6.4), through the `video.make` op. From then on the tab shows the film in hand in the place of the form: four steps (Set up, Story, Pictures, Film), what happens now, the contact sheet, a meter while it records and renders, then the film, or the reason why there is none. The form comes back with "New film", once nothing is being made; what was typed is kept, and "Back to the film" stands above it. "See its session" goes to the film session, and is "Answer in its session", filled, when the session asks something. A failed film also has "Try again", which renders the storyboard once more. Setting up and rendering have a Stop. When the film session was closed the tab says so and offers "Make it again" with what was asked for; under a film that is there, it says that the film can no longer be changed.
- **Storyboard first** starts as the default in Settings says, and holds for the one film. While a storyboard waits, the tab says "Here is the storyboard. Nothing is recorded until you agree." over the pictures, and both answers stand under them and stay there while the pictures scroll: the field "Change something…", and "Record and render" with Stop. That is the step Draw, and so is the drawing of the pictures before it. The contact sheet is cut into its pictures, so that each is a tile and none is blank; a click shows one large.
- A walkthrough in chapters has a tile for each chapter under the picture, and the state names the one in hand: "chapter 2 of 3". A chapter that is missing has "Make chapter 2" once nothing is being made.
- The tab has one film in hand. Make while another is being made shows the new one, and the earlier one goes on in its session.
- **Change something** sends the text to the film session with the `session.send` op, which uses the delivery queue (`ci_fix.rs` `queue_delivery`), never by typing straight into the terminal. The field is also there when the session stopped before there was a film, so that the person can tell it to go on.
- The tab's fields are held per worktree in memory. The film is found again by its session or in the index (6.6), so closing the tab or the app loses no film.

**Ways to open it**

- "Show me how…" in the sidebar row's "…" menu (worktree and session rows) and in the session header's "…" menu.
- The film button at the end of a row of the Pull requests page (it is ▶, and plays, when that pull request has a film) and "Explain with a video" in the Pull request tab ("Make a new film" in the menu of its film, when there is one): these start the film at once with the saved defaults and open the tab on its progress. A film session that is already there for that pull request is shown instead of starting a second one. So is one that only starts, also when Make asked for it. Another film that starts in that tab is stopped: a tab has one film in hand. The Pull requests page has the button only for a repository that is a project here, because a film needs its code.
- "Show me how…" in Jump, and a row "Show me how: <typed text>" when the typed text matches nothing else.
- `glasscode video make` (6.7), which is also how an agent does it when asked in plain words.

### 6.2 The Films page

A sixth view in the rail, "Films", after Pull requests.

```
▣ Films 24            [ Search ]  All projects ▾  [+ New film]
┌────────────┐ ┌────────────┐ ┌────────────┐
│  picture   │ │  picture   │ │  picture   │
│       1:07 │ │       1:32 │ │ 3 ch · 8:12│
│ The cach… …│ │ PR #412   …│ │ Catch up… …│
│ shop·Today │ │ shop·Today │ │ shop·2 Dec │
└────────────┘ └────────────┘ └────────────┘
```

- Every film on this machine, newest first, with its picture, title, length, project, subject and date. The films of a project that is hidden in the sidebar are left out. A film being made stands first and shows its progress and a Stop. That is a film whose storyboard is being recorded and rendered: one that is still being written shows in its tab only. One whose storyboard waits for the person has "Look at the storyboard" in the place of its picture, which opens the tab.
- The chapters of a walkthrough are one card, with the first one's picture and "3 chapters · 8:12". A click opens the tab, where a chapter is picked and has its own actions; the "…" menu plays each chapter too, and has the rest for each when the walkthrough has no tab. One that has not all its chapters says "1 of 3 chapters". Search finds the card by the words of any chapter, and Delete… names the chapter it removes.
- A card: a click on it plays the film. The "…" menu has Play, Show in folder, Copy path, "Copy path of the compact file" (when there is one), Save a copy…, See its session (when it still exists) and, after a line, Delete…. "See its session" opens the film session, which can still change the film, and the source session when the film session is gone.
- Delete… asks first. It says so when the film is the only one of a film session that is still open, because the storyboard goes with it. The film's file is tried first: one that a player holds open, as Windows lets it, stays, and so does all it can be changed from.
- A film whose file is gone says that, and offers only Delete….
- Search finds each word in what the card says, in the request and in what the film teaches. The filter lists the projects that have films.
- "New film" opens the tab with its form in the session last shown.
- An empty page says what the feature does and where to start one, and has "New film" in the middle.
- The list and the pictures are read in the background: when the app starts (the strips of 6.7 need the list too), when the page opens, and when a film was made, played or deleted.

### 6.3 First use and the engine

Before the first film, on a background task, with its state shown in the tab:

1. **Node.js.** Find `node` in the login environment (`agents::resolve_program`) and read its version. Missing or older than 20.9: "Films need Node.js 20.9 or newer" with a link to nodejs.org, and stop.
2. **Engine.** If `~/.glasscode/show-me-how/engine/` does not hold the pinned version: download the tag's tarball, check its SHA-256, unpack it with the system's `tar`, and run `npm ci --omit=dev` as `node <npm-cli.js>`. Work in a `.part` folder and rename at the end; a stamp file names the version. The pin is a constant in `glasscode_core`.
3. **ffmpeg.** Use the `ffmpeg` on the person's PATH when it can write H.264 (on Windows only an `.exe`: the engine starts it without a shell, and Node.js refuses a `.cmd` then); otherwise fetch one, once, into `~/.glasscode/show-me-how/ffmpeg/`: version 6.1.1 from the release `b6.1.1` of `eugeneware/ffmpeg-static` on GitHub, about 30 MB. The address, the size and the SHA-256 for each kind of computer are constants in `glasscode_core`, and the file is checked before it is unpacked or run. No package manager and no install script takes part. Node.js unpacks it, its licence is kept beside it, and it takes its place when it can write H.264. A computer the release has no program for (Windows on ARM) is told to install ffmpeg: in the tab, by `video check`, and before the engine is fetched. The app passes the one it chose as `FFMPEG_PATH` on every call, so the engine never looks in `~/.show-me-how/`, which a session could write.
4. **Voice.** While Gemini is the voice and no key is saved, one line under the form says that this computer's voice reads until there is a key, with "Add a key", which opens the card of 6.5, and "Keep this voice". That button saves this computer's voice as the default, so the line does not come back. When Gemini was picked for the one film only, the button changes that film and leaves the default. What the first film fetches is one line there too, with the whole list behind "Details".

`~/.glasscode/show-me-how/` is classed Authority, as `voice` is: the code in it runs with the key in its environment, so no session may change it.

### 6.4 The film session

Glasscode starts an ordinary interactive session, marked as a film session (a saved field with its folder, subject, request, length and voice), with a first prompt and a brief file. A film it renders is filed under that field, not under what the storyboard says of itself.

| Subject | Worktree | The brief holds |
|---|---|---|
| A session | the same worktree as that session | the digest of 6.8 |
| A pull request | `video/<n>`, at the pushed head, where a bare `git push` goes nowhere (a twin of `git::checkout_review`). A branch of that name with someone's own work on it is left alone, and the film is refused | title, body, author, files, and where the diff is |
| A topic | the worktree it was asked in, else the project's own folder | the topic text, how to tell a question about the code (the code is the source) from a general subject (what the agent knows, and only what it is sure of), and the digest (6.8) of the session it was asked in, with how to tell whether the two belong together |
| A branch (no session, or a terminal) | that worktree | commits and diff since the base branch, uncommitted changes included |

- The app picks the slug (`session-<id8>`, `pr-<n>`, or the engine's `slug.mjs` of the topic or the branch), runs `work.mjs start`, and writes `brief.md` into `<worktree>/.show-me-how/<slug>-video/`, kept out of git with `git::exclude`. Nothing an agent must read lies outside its worktree. A folder that is there already is never used again, as a stranger's branch can bring one: the next film is `<slug>-2-video`.
- `--session` or `--pr` with a topic narrows the film: the topic is then its request. `--since` puts its moment into the request, so that such a film does not replace the one of the whole session.
- The first prompt is short: the kind of subject, the length in seconds (or, for as long as it needs, that the agent sets it once the lesson is planned), the tone, captions and music when they are off, the voice when one was asked for, the brief's path, the storyboard's path, and "run `glasscode video guide` and follow it". It travels as a command-line argument, so the brief is never in it. Of a topic or a branch it has only the folder's name, in plain letters, digits and dashes; of a pull request or a session, no title.
- Claude also gets a second skill in Glasscode's plugin, `skills/show-me-how/SKILL.md`, and Codex a line in its instructions. Both say: to make a film, or when the person asks for a video of something, run `glasscode video make`; inside a film session, follow `glasscode video guide`. A film session that runs `video make` itself is refused, or each would start the next.
- The agent defaults to the source session's agent and account, and the person can change it in the tab.
- **Trust.** One function (`video::start::quarantine`) settles it, and the session is marked before its agent starts. It is quarantined when the session it is about or the session that asked is, when its worktree has a stranger's files, and when the pull request's author is not trusted, by the rule for a review. A pull request whose author cannot be read makes no film.
- **A stranger's files.** They are in a worktree where a quarantined session works. They are still there when that session is closed, so the checkout of a pull request (`review/<n>`, `video/<n>`, `pr/<n>`, or a folder Glasscode made for one) counts as a stranger's too, unless a review or a film session for a pull request works there and is not quarantined: its author was looked up when it was started. While the record of the origins cannot be read, nobody knows which sessions are quarantined, and no film is made.
- **It is not that branch's session.** A film session often shares another session's worktree and branch. It has no pull request and no piece of work of its own, so failed checks are never sent to it, its turns say nothing of the branch's work, and the archive of a removed worktree leaves its conversation out.
- The film session stays until the person closes it. Its scratch folder is cleaned (`work.mjs clean`) when the last film it made is deleted, when its session is closed, or when its worktree is removed, whichever comes first. The app's work folder for that storyboard (6.10) goes with it, recordings and all. With these limits:
  - The engine removes the folder only for a film that is there. A session closed without one leaves its storyboard in the worktree, out of git; only the app's folder goes.
  - With the worktree, only the app's folder is removed by hand: a program that looks at the other one would keep git from removing it.
  - While a film is being made from the folder, cleaning waits for its end. When the worktree goes, that film is stopped. When only the session is closed, a film that the person agreed with is still made, and one whose storyboard they have not decided on is stopped (6.9): nothing else can show it to them.
  - A film session does not move to the server, and neither does its worktree while it is open: the server has no films, and would keep neither the film's field nor the quarantine. The move says so before it stops an agent.

`glasscode video guide` prints Glasscode's own steps and how a film teaches, then the engine's `comedy.md`, `storyboard.md` and example, then its catalog. The steps:

1. Read the brief. Plan the lesson before any storyboard and write it to `lesson.md`: the one question, who watches, the one example, the plain story, the names it explains, what stands for what in the pictures, the gotcha and the one sentence a viewer must repeat. For code, and for work that was done, also the list of all that matters, each with the file, line or commit that proves it and the words of the story that say it. Nothing goes in the script that is not in the lesson.
2. Write the storyboard from the lesson, with `"length"` as given, or as the lesson needs.
3. `glasscode video lint <storyboard>` until it is clean.
4. `glasscode video preview <storyboard>`, open the sheet, and fix what does not read. At most three full sheets.
5. `glasscode video render <storyboard>`, with the voice the first message names. An agent whose shell stops long commands adds `--detach` and then runs `glasscode wait <id>`. When the render waits for the person to look at the storyboard, the agent ends its turn; when it answers "Not rendered, the person asks: …", it changes the storyboard, goes through 3 and 4 again and renders again (6.9).
6. End with the sentence the film teaches and the sources, one per line; for a general subject "general knowledge" and any file used.

A section after the steps says when to make a film in chapters and how (6.9).

**How a film teaches** is Glasscode's own, because the engine has nothing on it: its films were funny and looked good, and explained little. The agent stands between the people who built a thing and those who have to decide about it. The viewer is a manager who does not read code (the owner's words, 2026-12-29: hardly anyone reads a diff any more, and what was done, and why, still has to be understood), and is not spoken to as a child. The agent plans the lesson in this order: the question and the viewer; one example that goes through the whole film, and through the system from part to part, for a change once as it was and once as it is now; a plain story in which each idea follows from the one before; every name kept, and explained once (what it is, what it does with the example, why it was taken); one picture for it; a list of all that matters, each with the words that say it, so that nothing is dropped for a smoother story; the whole said back at the end; and a reading as that manager. Only then come the scenes. The jokes come second: a line before `comedy.md` says that a joke that costs clarity goes, and one before the engine's example that nobody is to copy how it talks. Agents did, and the narration came out in quips that did not join.

**How each kind is told** is in the brief, as it depends on what the film is about: a change as before, what changed, why, and what it means; a session as what was wanted, what was done, why this way, and what came of it. It stands outside the data markers, in Glasscode's own words. **A topic comes with the session it was asked in.** Without it, a person who built a classifier with one method and asked how it differs from another got an example about something else. The tab hands on the session it was opened from, and the command the one it runs in. A session of another project, one on the server, a film session and a terminal are left out. As the asker it already counts for the quarantine.

**The length follows from the lesson.** Films that explain came out at two spoken words and more for each second (504 words in 221 s, 487 in 235 s, 625 in 299 s), so the guide says 120 words a minute, and about 600 for 300 s. It used to go by the engine's guess of one and a half: a script for five minutes ran three and a half, and stories were cut that had room. A given length means fewer ideas, each told whole. When nothing is chosen and the request itself asks for a short film or a long one, that is a given length too: 60 s and 300 s. The skill that sessions have says the same to the agent that runs `video make`. The engine's `lint` warns of every script over 180 words that it is too long, whatever the storyboard's `length` is. An agent that listens cuts the explanation, so Glasscode leaves that warning out when the words fit the `length` that the storyboard has (`Work::own_warnings`).

The guide is long, and Codex's shell leaves out the middle of a long answer, so the steps tell an agent whose shell does that to write the guide into the film's folder and read it in parts.

The skill's description is all that Claude sees of it before it chooses. It says that this skill goes before other video skills when a video is to explain work, unless the person names another tool: people have general video skills whose descriptions claim every video, and Claude took one of those.

### 6.5 The narrator and the key

- One Gemini key for the whole app, kept in the system keychain (`core::keychain`, service "Glasscode Gemini"), never in a file. The uninstall list in `portability.rs` learns the service. The one exception is a debug build that is told a file by `GLASSCODE_GEMINI_KEY_FILE`, so that a check copy never touches the person's own key; a release build does not read that variable.
- A card in Settings › Integrations, "Show me how", with the steps: "1. Make a free key" (opens aistudio.google.com/apikey), "2. Paste it here" (a masked field). Save calls Gemini once with the key and keeps it only if it answers, as the Linear card does. The call reads one line of the list of models: a recording would cost one of the day's free requests. A refusal is said in the app's own words, never in Google's, which could repeat the key. Once there is one, the row reads "Key saved", with Change, which shows the steps again and saves over the old key, and Remove.
- The card also holds the defaults: voice, narrator, length, captions, music, and "Storyboard first".
- `glasscode settings` lists the key as a secret; no command sets or prints it. The defaults are the settings `films.*`. Only the person changes `films.voice`, because it says whether a script goes to Google when nobody names a voice, and `films.storyboard_first`, because it holds agents back.
- The app passes the key to the engine process as `GEMINI_API_KEY` in that process's environment only. The engine's environment is the login environment without `GEMINI_API_KEY`, `OPENROUTER_API_KEY` and `SHOW_ME_HOW_GEMINI_KEY`, so a key from the person's shell is never used.
- Voices offered: Gemini (greyed out without a key), this computer's voice, none (text and music). Without a key the default is this computer's voice. The saved default is Gemini until the person chooses another, and that means "Gemini when it can": a film that falls back for want of a key says so only when Gemini was asked for by name.
- `lint` and `preview` record nothing, so they never get the key. The engine refuses the Gemini voice without one, so for a film that is to have a voice they run with this computer's, and with none for a film without one. The picture drawn after a Gemini render is part of that render: it needs the recordings, so it runs with the same voice and the key.
- **What leaves the machine.** With the Gemini voice, the narration lines of the storyboard go to Google. Nothing else does. A project marked `local_only` never uses Gemini: its films use this computer's voice, and the tab says why. The project is the one the storyboard lies in: a shell tab of another project does not change whose rules hold. The voice is settled when the engine is about to start, after the wait for the person, for the film's turn and for a download, so a key that was removed or a rule that was changed meanwhile counts. A project whose rules have no name for it yet, and a film of no project, go by the default rules, as they do for the server. Rules that cannot be read count as "stays here".
- When the narrator cannot record (no network, the day's free requests used up), no film is written; the tab says why and offers "Use this computer's voice".
- The repo's own `show-me-how.md` (mascot, font, colours) is honoured through `--cwd`; its `tts` line is not. In a worktree with a stranger's files (6.4), `--cwd` is the project's own checkout, or the engine's own folder when there is no other checkout, because a stranger's copy could name any font file on the computer. This holds for `lint`, `preview` and `render`, and also when the person asks for the film.

### 6.6 The ops and the films

A new op group, `video`, with its own gate row.

| Command | Does | Effect |
|---|---|---|
| `video make ["<topic>"] [--session <s>] [--pr <n>] [--project <p>] [--agent claude\|codex] [--length auto\|quick\|standard\|long\|walkthrough] [--tone <t>] [--voice gemini\|system\|none] [--since <when>] [--storyboard-first] [--open]` | starts a film session; answers with the session's id, and the film's name, brief and storyboard | Create; long, cancellable |
| `video check` | Node.js, the engine, ffmpeg and the key: there or not, never the key | Read |
| `video guide` | the guide of 6.4 | Read |
| `video lint <storyboard>` | the engine's `lint` | Read |
| `video preview <storyboard> [--at <t,t>]` | writes `sheet.png` beside the storyboard, answers with its path and notes, and shows it in the tab | LocalWrite |
| `video render <storyboard> [--draft] [--voice gemini\|system\|none] [--chapter <n/of>]` | records, renders, files the film; first shows the storyboard when the person wants that | Create; long, cancellable |
| `video list [--project <p>] [--session <s>] [--pr <n>]` | the films on this machine | Read |
| `video open <film> [--folder]` | plays a film, or shows its folder | Navigate |
| `video delete <film>` | removes a film | Destructive; the person only |

- `video make` answers once the session is there. The film's own id does not exist before the first render, so `id` is the session's: it is what `video list --session` and the undo (closing it) take. It can be stopped until the session starts.
- `glasscode show` is taken (`app.open`), so the noun is `video`, with `videos` and `film` as aliases.
- A storyboard path must lie under `.show-me-how/` in the calling session's worktree. Any other path is refused before the engine starts, and one on another drive or another computer before the disk is touched. A link or a junction on the way is refused, and so is a name that ends in a space or a dot, which Windows can read as another one. So is a path that leads into a project by another name, because the gate read the rules of the project the path names.
- The storyboard is read once, when it is the film's turn, and the pictures it names with it, through an open that follows no link and takes no file with a second name. The engine gets copies (6.10). What the session changes later changes nothing.
- The engine runs through a process helper modelled on `runtime::driver::Proc`: no shell, a cleared and rebuilt environment, stderr read as it comes so that `NN%` becomes the job's progress, and `sys::end_tree` on cancel.
- One render at a time on the machine; a second waits and says so. A session has one render that waits at most, for its turn or for the person; another is refused. A render that waits for the person does not hold the machine's turn: other films go on.
- `--chapter 2/3` says which chapter of a film a storyboard is, of 2 to 4. Only a film session can say it, because the chapters are parts of what that session was asked for.
- **What an agent is told.** A storyboard is an agent's text, perhaps written after reading a stranger's. Its title is kept to 80 letters and the sentence it teaches to 160, both without control characters. A reply to anyone but the person is marked as data, as the reads of git and of pull requests are, except `check` and `guide`. The log of what agents did is read by agents too, without that mark, so it says that a film could not be made, or was stopped, and not why: the tab says that. `video list`, `open` and `delete` name only films of projects the caller may read by name.
- **Permissions.** The `video` group, and the reads `check`, `guide`, `lint` and `list`, are allowed for every kind of session at every level, with two exceptions: `video make` follows the rules for starting a session, and `video delete` is the person's. Reason: the person asked for this film, a render writes only into Glasscode's own folder, and what it can spend is a few of the person's daily Gemini requests, one render at a time. This also covers a film session that an agent or the CLI started, which is marked Automation for life and would otherwise meet a card at every render.
- **The CLI and long jobs.** A typed `glasscode` command for an op in `LONG` runs detached and then waits, printing the job's changed progress on stderr and its result at the end; `--detach` prints the id and returns, for agents whose shell tool has a time limit. An op that passed an approval card gets a job as well, so it has progress and cancel.
- **Storage.** A film is `~/.glasscode/videos/<id>.mp4` with `<id>.png`, and one line in `~/.glasscode/videos/index.json`: id, title, the sentence it teaches, subject kind and reference, project, session, film session, length preset (of a film that was as long as it needs, the nearest one), seconds, bytes, voice, whether it is a draft, chapter (the group, the number and how many there are), created. A film of the same subject and the same request replaces every earlier one; a different request makes a new film. A topic nobody put in words is known by its title alone, so there it must also be the same session's. A draft never replaces a whole film. A chapter replaces the same chapter of the same story. What an earlier telling had besides, more chapters or one film of it all, goes when the last chapter is filed and not before, because the new story may stay unfinished. One film of it all replaces the chapters. The id of a film is in the index before its file is written, so a film that was never filed is removed by the next render. The folder is the app's: sessions never read or write it. Removing Glasscode's data removes the films, so the card offers "Save a copy…".
- The picture is the middle tile's frame, drawn with the engine's `preview --at`.

### 6.7 When a film is ready

- The tab shows it. A notification is headed "Film ready" with the title below it, and its Play plays the film without bringing Glasscode's window forward. It follows the delivery rules of every notification, the quiet hours among them. Where they give no popup, as when the window already shows the film's place, the window itself says "Film ready: <title>" for a moment. A film of a hidden project says nothing. The film session ends its turn right after, and that turn gives no popup of its own, unless it needs the person.
- A strip at the top of the source session and of the film session, under the session's header and as high as it: the film's picture, "<title> · 1:07", Play, Show in folder and ✕. It is the app's, not part of the transcript, and goes when dismissed. It speaks of the newest film only. Dismissing is remembered for each film in `state.json` (`film_strips_dismissed`), so it holds for both sessions and after a restart, and a newer film shows its own strip. The film stays on the Films page.
- **A walkthrough in chapters is told of once**, when it has all of them: "Film ready: <title> · 3 chapters". One popup for each chapter would call the person three times for one thing they asked for. Its Play plays the first chapter; the strip has "Pick a chapter", which opens the tab. A chapter that is made again later brings the strip back; only the last one gives the popup again, because the walkthrough ends with it. When a story is told again in another number of chapters, its newest chapter says how many there are: those of the earlier telling do not count, and while one of them is there the walkthrough is not whole.
- A storyboard that waits for the person has a popup of its own, "Storyboard ready", and its Open shows the tab. It takes the place of the "finished" of that turn. A render that ends "not rendered" leaves the turn its normal popup.
- The Pull request tab shows the newest film of that pull request as a row of its card, with Play and a "…" menu, and without a ✕: that is where the film is found again.
- For a pull request, when the film is over 10 MB, a second render with `--draft` is kept next to it as the one to drag into GitHub, and "Copy path of the compact file" stands beside "Copy path".

### 6.8 The digest of a session

A new builder in `glasscode_core`, run in the background, that writes the brief for "what did this session do". No model is called. It holds, in this order and with every text scrubbed by `words::scrub` and marked as data:

1. Title, agent, branch, dates, the ticket and the pull request with their state.
2. Every message the person sent, in order, each clipped.
3. One block per turn from the journal's turn reports: how it ended, commands, files, commits, failed steps and what followed, questions asked. The closing reply of each turn comes from the transcript, not the journal's 200-character excerpt.
4. Plans, todos, and a note wherever the conversation was compacted.
5. Commits since the session's first turn, a diff stat, and a bounded diff from that base to the work tree, committed work included.
6. The finish result and what is still open.
7. A plain note of anything cut, and of other sessions that share the worktree, whose changes cannot be told apart.

The transcript is paged whole with `transcript::read` cursors, not read from its last megabytes. A session older than the journal's 30 days has no turn reports: the digest then rests on the transcript and git alone and says so. The base is the first turn's recorded head. When an amend or a rebase took that commit away, or the first turn has no record of one, it is the merge base with the default branch, and the digest says why. Commits that came in from the default branch since the base are left out, with the files that only they changed, also after the branch itself was merged there; the digest says how many. A file whose name says it holds secrets is named and not shown, an `.npmrc` among them, whatever is in it.

The digest is bounded at about 60 KB. When it does not fit, a message over 6,500 characters, which holds a paste, first keeps only its beginning and end. Then the rest is cut in a fixed order, the middle of long replies first and the person's messages last. No message is left out. Only the newest three plans and 40 to-dos are told, whatever fits.

`--since` (and Catch me up) limits items 2 to 5 to what happened after a moment. Without the commit its first turn began at, git is compared from the last commit before that moment.

### 6.9 The three extras

**Catch me up.** Glasscode records when each session was last shown (`last_shown` in `state.json`). When the person opens a session they have not looked at for a day or more and it finished turns since, a strip says "5 turns since you were last here", with "Catch me up" and ✕. It makes a film from a digest limited to that time, with the length, the narrator and the voice of the settings. Also `glasscode video make --session <s> --since last-seen`, and "What I missed" in the tab.

- A session is shown while it is at the front of the window and the window is the one in use. Behind a file or the "Show me how" tab it is not shown. The moment is written when a session comes to the front and when it leaves, by one watcher of the window's changes; a tick of the app, or a session that starts in the background, writes nothing.
- The offer stays, from the same moment, until it is taken, put away, or a later visit after a day finds something else. It is held in memory: after a restart the session was seen.
- `last-seen` is the moment before the present visit. A session with no such moment yet is refused, with the advice to say how long ago.
- The strip stands in the place of the film strip (6.7) and goes before it: it is about now, and the film stays on the Films page. Terminals, film sessions and sessions on the server have none.

**Storyboard first.** When ticked, `video render` does not record at once. It reads the storyboard, draws the contact sheet, and waits for the person: "Record and render" goes on, text in the field ends the op with "Not rendered, the person asks: …", and Stop cancels. The agent revises and tries again. No voice is paid for until the person agrees.

- The film is made of the storyboard as the person saw it, whatever the session writes meanwhile. The pictures they look at are the app's own copy, in the folder of that render (6.10). The sheet beside the storyboard is the session's to write, and is not shown while a render waits.
- "Record and render" is there while those pictures are on the screen, and agrees with the render they belong to. While a film of an earlier chapter shows, "Look at the storyboard" stands in its place.
- While a render draws those pictures and waits, the session's `video preview` is refused: it would leave the session with another storyboard than the one that is decided on.
- The wait has no time limit, so the agent does not sit through it: the guide has it end its turn, and `video render` and `glasscode wait` stop following such a render at once, with exit code 4 and words that say so. A change then reaches it as a message, when the session is not following the op; else it is the op's answer. A session that asked once how far the op is looks for some seconds as one that follows it. So the answer counts only once the session has fetched it, and else the message is sent after those seconds. What the person reads of the op themselves does not count. A session can hear a change twice, and never not at all.
- The person's words are theirs, so they are not marked as data. The answer has nothing of the storyboard in it.
- An agent can ask for this with `--storyboard-first`; it cannot switch off what the person's settings say, and only the person changes that setting. It is looked at again when a film is rendered: a film session that was started before the setting was switched on waits too, unless the person said no for that film. An agent in any other session has no tab that could show its storyboard, so its `video render` is refused while the setting is on, and is told of `video make`.
- A render the person starts themselves never waits. "Try again" is one: it reads the storyboard as it lies there then.
- An app that is closed ends the wait. The tab then says that the session stopped before there was a film, with the sheet and the field.
- A render that ended for a change is no film and no failure: the log says "Did not make a film from …: you asked for a change first".

**Chapters.** One film has up to 300 seconds. When a Walkthrough, or a film that is as long as it needs, needs more, the agent writes two to four storyboards, `storyboard-1.json` to `storyboard-4.json`, each a chapter with its own title and one sentence to remember, and renders them in order with `--chapter 1/3` and so on. The title has no number: Glasscode says which chapter it is. The index groups them by what they are about and what was asked, and the Films page shows them as one card with its chapters. With "storyboard first", each chapter waits in turn.

### 6.10 Files

| Path | What | Class |
|---|---|---|
| `~/.glasscode/show-me-how/engine/`, `ffmpeg/` | the fetched engine, its packages, ffmpeg | Authority |
| `~/.glasscode/videos/` | films, pictures, `index.json` | the app's; sessions denied |
| `~/.glasscode/show-me-how/work/<hash>/` | where the engine works: `voice/` with the recordings, and for each call a `take-<id>/` with a copy of the storyboard and its pictures | Authority |
| `<worktree>/.show-me-how/` | brief, storyboard, its pictures, the contact sheet | scratch, out of git |
| `~/.show-me-how/voice/` | a week of recordings of the plugin's own films, where the engine looks too | the engine's |

A session writes its worktree at any time, and the engine has the person's rights, so the engine never reads or writes there, but for `work.mjs start` and `clean`, which make and remove a film's folder and refuse a link on the way. Each folder of storyboards has one work folder, named by a hash of its path. Copied in are the storyboard and the PNG, JPEG and WebP files its `src` fields name, at most 200 of them, 20 MB each and 100 MB together. A storyboard that names more is refused. Copied out is the contact sheet, beside the session's storyboard; while a storyboard waits for the person, the tab shows the one in the `take-` folder. A `take-` folder goes when the call ends. The recordings stay, so a film made again after a small change records only what is new. They go when the film is done with (6.4), or after a week without use. A folder that a render is using stays, also when the computer slept for that week.

## 7. Windows and macOS

- `npm` runs as `node <npm-cli.js>`; `npm.cmd` cannot be read by `script_target`.
- Unpacking uses the system's `tar` on both.
- The engine's code is the same on both, and its voice goes through PowerShell on Windows and `say` on macOS. Its own tests run on Linux only.
- No file is added to either bundle; the bundling scripts and the self-update are untouched.
- This work is built and run on Windows. macOS branches are written and reviewed but not run; the pull request says so.

## 8. Risks

- **A film can be wrong.** The guide's facts-with-proof step and the sources in the final message are the guard. A film of a session also depends on the digest; item 7 of 6.8 says what it could not know.
- **A storyboard written after reading a stranger's text is untrusted.** The engine treats it as data, works on copies in the app's folder, and refuses picture paths outside the storyboard's folder (`make.mjs` 147-155). The stranger's `show-me-how.md` is not read. A picture itself is still decoded by the engine's image library, which is fetched at the version the engine pins.
- **A session can change its folder while the app looks at it.** The app reads the storyboard and its pictures there, and writes the contact sheet, with the person's rights. On Windows every folder on the way is held open, and since an empty one can still become a junction, the system is asked where the open file really is before a byte of it is used. A file that is read keeps its names meanwhile, so a second one cannot be taken away before the names are counted. While the sheet is written, an open file of the app's keeps its folder from becoming a junction. On macOS the way is opened one name at a time, the names are counted before the file is opened, and the opened file must be the counted one; this part is written and type-checked, not run. Accepted: a storyboard that another program is replacing at that moment is not read, and the command says so.
- **A week-old work folder can be used again while it is removed.** It is moved aside and looked at once more before anything in it goes. Accepted: a preview that begins in the instant between can fail once, and the next one works.
- **Any worktree's `show-me-how.md` can name a font file.** The engine reads it from every worktree that has no stranger's files (6.4), and an agent can write it there. It can make the engine open a file as a font, not show its text.
- **A film that is tried again is not shown again.** After a render failed, "Try again" makes the film of the storyboard as it is then, and the session could have changed it since the person agreed. Accepted: it is the person's own click, and the tab shows the sheet that lies there.
- **A film's checkout can still be pushed from.** `pushRemote` stops a bare `git push` there, as it does for a review. A push that names a remote and a branch goes through, when the session's profile and the person's rights allow it.
- **A review session that moves to the server loses its quarantine.** The server's session has no origin, so it runs there as the person's own. That is so for every quarantined session and older than films; only film sessions are refused the move.
- **A stranger's branch under another name is not known.** Someone who fetches a pull request by hand, into a branch and a folder of their own naming, has a worktree that counts as theirs once no quarantined session works in it.
- **The tarball's checksum.** GitHub makes tag tarballs on request and has changed their bytes before. If the checksum fails, the message says so and nothing is run; the fix is an asset attached to the engine's release.
- **Node.js is missing for some people.** This is the known cost of the Node engine, and how often first use stops there is the signal for a Rust engine.
- **GPL ffmpeg and LGPL libvips are fetched onto the person's machine**, never into the bundle. The tab names what is fetched and from where. ffmpeg's SHA-256 was taken from the release on 2026-12-25: it says that the file is the same one, not who built it.
- **npm still installs the engine's packages** (`npm ci`), at the versions and checksums of the engine's lock file. Their install scripts run, with no key in their environment.
- **ffmpeg can read the Gemini key.** The engine starts it with its own environment, which holds `GEMINI_API_KEY` during a render with that voice; only a change in the engine can take it out.
- **The digest can still mistake whose work a commit is.** A turn's report counts a commit by when it was made, so one that a colleague made and this session took in within the same turn counts as its own once the branch is merged. A file that both changed shows both. When the branch was moved forward to a newer default branch, and a commit that came with it changed a file the session changed too, that commit counts as the session's, and so do those after it: it looks the same as work that the person committed and merged. It can also leave out work of the session: once the branch is merged, a commit from before the first one it knows, in no turn report and with no file from one, counts as the default branch's.
- **`words::scrub` knows the shapes it knows.** A secret with no known prefix, in a sentence, under a name that does not say so, is not recognised. Nor is one under a name that says how many tokens there are or of what kind (`max_tokens`, `token_type`, `tokenizer`), or one without quotes after a type (`password: str = …`): memory refuses a text that the scrub changes, so it must leave settings and code alone.
- **"Show me" is already a label in the manager's chat.** The feature's name in the interface is always the full "Show me how", and its page is "Films".

## 9. Decisions

**The owner's**

1. The Node engine, fetched on first use (2026-12-25).
2. A tab beside the session and a Films page (2026-12-25).
3. One key, pasted once into the app, for every project (2026-12-25).
4. A render for a stranger's pull request is not a problem to guard against (2026-12-25).
5. Catch me up, the storyboard first, and Walkthrough are in (2026-12-25).

**The author's, for the owner to overrule**

1. A fresh session writes the film, never the session it is about.
2. Films live in `~/.glasscode/videos/`, not in the repo.
3. The `video` group is allowed without a question for every session (6.6).
4. Without a key the voice is this computer's; OpenRouter is not offered; a key from the shell is never used.
5. A `local_only` project never uses the Gemini voice.
6. ffmpeg from the person's PATH is used when it is good enough.
7. A pull request's film uses its own worktree `video/<n>` at the pushed head.
8. A film session stays in the sidebar as an ordinary session until it is closed.
9. Server sessions get none of this in this version.
10. A walkthrough in chapters gives one popup and one strip, not one for each chapter (6.7).
11. The catch-up strip goes before the strip of a film that is ready (6.9).
12. An agent cannot switch off the person's "Storyboard first" (6.9).

## 10. How it is checked

- Unit tests in `glasscode_core` with a stand-in engine script: the version check, the fetch, the path rule, each reply's parsing, progress, cancel, the index, the digest.
- The ops goldens, the capabilities inventory and its baseline, regenerated on the integration branch after each slice.
- On screen on Windows, in a copy of the app with its own `GLASSCODE_HOME`: a film of a real session, of a real pull request and of a topic; with a key, without one, and with Node.js off the PATH.
- The real engine once per slice that touches the contract, with `--tts silent` and `--tts system`, so no check spends the key.
