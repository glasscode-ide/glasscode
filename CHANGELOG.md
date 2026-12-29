# Changelog

What changed in Glasscode, for the people who use it. The form is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

A pull request that changes what a person sees or does adds a line under "Unreleased". A release
gives that section its version and date ([`docs/releasing.md`](docs/releasing.md)); its text
becomes the text of the GitHub release.

## [Unreleased]

### Added

- Windows: Glasscode updates itself from its GitHub releases. It looks every few hours (Settings ›
  Updates turns that off; "Check now" looks at once), downloads a newer release, checks it against
  the release key, and installs it at "Restart to update" or when it quits.
- Windows: each release has a zip beside the installer, a copy that needs no installation.
- The installer and the zip carry the licence texts: Glasscode's, the fonts', and those of every
  Rust package in the programs (`THIRD-PARTY-NOTICES.html`).
- `glasscode --version` shows the version beside the build number.
- The Board scrolls sideways with the mouse wheel, and a GitHub board shows all its columns.
- A session's finish is told at once: within seconds of a Claude or Codex turn ending, its dot
  turns orange when it asks you something (and the notification says the question), or blue,
  "finished", until you open it. A small model reads only the endings the rules cannot (it runs on
  the session's own account, without tools). The manager knows it too: when it sent the session a
  message, it says the answer in the chat and aloud.
- Show me how: a narrated cartoon film that explains a session, a pull request or a topic, which
  can be your code or anything else. "Show me how…" in a session's "…" menu opens a tab where you
  pick what to explain, the length (as long as it needs, or 30 seconds to 5 minutes), the narrator
  and the voice. An agent of yours, in a session of its own, first plans the lesson for someone who
  does not read code: one story with one example from start to end, every service and technical name
  explained when it first comes up, and nothing important left out. Of a change it tells how it was
  before, what is different, why, and what that means. A topic is explained with the work of the
  session you ask in. Then the agent writes the storyboard, and Glasscode draws and records the film
  on your computer, with the computer's own voice or with Gemini's and a key of yours. You can look
  at the storyboard before anything is recorded, and ask for changes. A button on a pull request
  makes a film of it, or plays the one there is; "Catch me up" makes one of what a session did while
  you were away, and the Films page lists all of them. It needs Node.js 20.9 or newer; the first film
  fetches the rest. Tried on Windows only
  ([`docs/show-me-how.md`](docs/show-me-how.md)).
- "Open main worktree" in a project's "…" menu opens the project's own folder: the session last
  used there, or a shell when there is none, with its files beside it. The Files tab now opens the
  folders git ignores too, finds ignored files such as `.env`, and shows the files of a project
  without git (there the menu says "Open project folder").
- `glasscode video make`, `list`, `open` and `check`, and the commands an agent makes a film with.
  A command that takes minutes, such as `video render` or `project import`, shows how far it is, and
  `--detach` answers at once with a number for `glasscode wait` and `glasscode cancel`.

### Changed

- The New session dialog is new: pick the project and where it runs, then a new branch, a pull
  request, a branch or a worktree to start from, and the agent with its account and model. A new
  branch can start from another branch than the default, `#123` or a pull request's link finds that
  pull request, "Create more" keeps the dialog for the next session, and Ctrl+Enter (Cmd+Enter on
  macOS) creates from every field. Projects hidden in Settings are not listed.
- Claude's reminder a minute after each turn ("Claude is waiting for your input") no longer turns
  the session orange or sends "needs you"; neither does its terminal bell. Messages to a finished
  session are typed in instead of waiting for you, and `session send` says "Sent" when it is typed
  in at once.
- Codex sessions on macOS show working, finished and needs-you as on Windows.
- A session's dot is green whenever it works: also for a turn another session's message began, a
  turn a Stop hook keeps going, a very short turn, and work going on after you answered a prompt
  (here, on the phone or the glasses). It stays green for 2 s after a turn ends, so it does not
  blink, and while a turn's work goes on by itself (up to 30 minutes).
- A message you send to a Claude session through the manager, its voice or `session send` goes in
  while the session works, as one typed in its chat does: Claude reads it at its next step, and
  several can be sent in a row. They no longer wait for the turn to end, nor 10 s after the one
  before, nor behind a CI fix that waits. A long message gets more time to land in the box before
  its Enter, so it is less often left unsent there. Messages from another session, the CI fix,
  the manager's own nudges and Codex sessions still wait for the turn to end.
- The phone's and the glasses' voice finds sessions with the Mac's search again: the Mac refused
  it, so the phone answered with its first 15 sessions, not searched and of every project. A place
  opened from the phone or its voice opens on the Mac again too.
- On the phone and the glasses you can ask the manager several things in a row: each is answered
  right after the one before, as on the Mac. The phone no longer answers "ask again in a moment",
  the Mac holds a phone's question while the manager answers another one instead of refusing it,
  and the voice passes each request on at once instead of keeping it for later. "Stop" also drops
  the requests that wait.

- Glasscode is licensed under the Apache License 2.0.
- The interface is new: one shell with Today, Sessions, Board, Pull requests and Settings, the
  Jump field, themes, backdrops and a scale for the whole interface.

### Fixed

- A session started from a stranger's pull request in the New session dialog is held to the same
  limits as one from the command line or from a ticket.
- New session: when the server's connection is gone, the dialog says so and can be used again, and a
  start that ends after the dialog was closed no longer closes another one.
- Windows: a notification is whole on one screen. With two screens of different scale it could come
  out too large, half on the one and half on the other. It also comes on the screen Glasscode's
  window is on, no longer always on the main one.
- Windows: with two screens of different scale, the window opens at its right size, also when
  Glasscode is started from the taskbar of the other screen. It could open larger than the screen.
- A long text in a notification or in the message at the foot of the window is cut with "…". The
  message could grow over the whole window and past its border; it now has four lines at most.
- Windows: a message that Glasscode types into a Claude session (from the manager, `session send`,
  the CI fix, or a change you ask of a film) is sent again. It was typed into Claude's box and stayed
  there without its Enter. A draft of your own in that box is seen again too, and nothing is typed
  over it.
- Windows: a Codex session that asks something before it starts, such as whether you trust the
  folder, turns orange and says so. It looked idle, and a notice in Chat called it Claude.
- `Glasscode --version` and `Glasscode --help` print and exit, as `glasscode --version` does. They
  used to start a second copy of the app beside the one already running.

No version is released yet. The builds so far call themselves 0.1.0.
