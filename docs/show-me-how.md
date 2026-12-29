# Show me how

Show me how makes a cartoon film, with a narrator, that explains a session, a pull request or a
topic. An agent of yours reads what happened, plans a lesson, writes a storyboard, and Glasscode
draws and records it on your computer. The film is an ordinary video file that you can keep or send.

A film can be wrong, because an agent wrote it. The last message of its session names its sources
(files, lines, commits), so check those before you pass a film on. Of a subject that is not in your
code it says "general knowledge": then the film is what the agent knows, and nothing here proves it.

## Make a film

1. Open the "…" menu of a session, in the sidebar or in the session's header, and choose
   **Show me how…**. A tab opens beside the session.
2. At the top of the box, pick what to explain: this session, its pull request, or a topic you
   type. The text can narrow a session or a pull request: "only the change in the checker". A topic
   can be about your code ("how the cache forgets") or about anything else ("the difference between
   a support vector machine and logistic regression"). It can also say who the film is for, and ask
   for "a short film" or "a long one".
3. Under the text, pick the length, the narrator and the voice, and which agent writes it when you
   have more than one.
4. Press **Make film**.

The tab then shows only the film in hand, and how far it is: set up, story, draw, record. A film of
30 seconds takes about four minutes, most of it the agent's writing, and one of several minutes can
take a quarter of an hour or more. You can go on working; a notification says "Film ready". **Stop**
ends the setting up or the recording and leaves no half-made film; a sentence in the field below
then takes it up again.

An agent writes the film in a session of its own, called "Show me how: …", on your own Claude or
Codex account. It uses that account's limits as any session does. **See its session** opens it. When
the agent asks something, the tab says so, with **Answer in its session**.

When the film is there you can play it, show it in its folder, copy its path or save a copy.
**Change something…** takes a sentence, "make the ending shorter", and the same session makes the
film again. The new film takes the place of the old one. **New film** brings the box back; the way
back to the film you have stays above it.

### Other ways in

- **A pull request.** The film button at the end of its row on the Pull requests page, or "Explain
  with a video" in the Pull request tab. The film starts at once with your saved settings. The page
  has the button only for a repository that is a project in Glasscode, because a film needs its
  code. When there is a film, the button is a ▶ that plays it, and the Pull request tab shows it
  with "Make a new film" in its "…" menu.
- **Jump.** Type "Show me how…". Words that match nothing else become a topic.
- **The Films page.** "New film".
- **In plain words.** Ask an agent in a session: "make a video that explains what you just
  did". It runs `glasscode video make`. If you have other tools for videos, say "with Glasscode". A
  session that the manager or another program started cannot start a film, and says so.
- **A terminal.** `glasscode video make` (below).

### How a film explains

A film speaks to someone who knows what the product is for and does not read code, such as a manager.
It is not for children, and not only for programmers. The agent plans the lesson before it writes a
scene:

- **One story, with one example.** Somebody wants something, and the film follows that through the
  whole system. For a change it goes that way twice: how it went before, and how it goes now.
- **Real names, each explained once.** The film says "Postgres", and then what that is, what it does
  in the example, and why it was taken.
- **For work that was done:** how it was before, what changed, why, and what it means for whom. Not a
  tour of the diff.
- **Nothing important is left out.** The agent lists all that matters first, and checks that the
  story says it. What had no room, it names in its last message.
- **A topic is explained with your work,** when the two belong together: the agent reads what went on
  in the session you asked in, and takes the example from there.

The jokes come after that. What it planned is in `lesson.md`, beside the storyboard, until the
session's folder is cleaned.

### Lengths

| Length | About |
|---|---|
| As long as it needs | what the explanation takes: the agent plans it first, then sets the length |
| Quick | 30 seconds |
| Standard | 1 minute |
| Long | 2 minutes |
| Walkthrough | up to 5 minutes |

A new film is as long as it needs, unless you pick another length or have one in Settings, or your
text asks for a short film (about a minute) or a long one (up to five). With a length of your own
the agent explains less, not faster. The length is what it aims at; a film is often a few seconds
longer.

**A film that needs more than five minutes** becomes two to four chapters, when it is as long as it
needs or a walkthrough. Each chapter is
a film of its own, and the Films page shows them as one card; a click on it opens the tab, where you
pick one. The tab says "chapter 2 of 3" while they are made, and you are told once, when all are
there.

### See the storyboard first

Tick **Storyboard first** to see the pictures before anything is recorded. A click on a picture
shows it large. The film waits for you, as long as you like:

- **Record and render** makes the film as you see it.
- **Change something…** sends the agent your words. It changes the storyboard and shows it again.
- **Stop** ends it.

Closing Glasscode ends the wait. The storyboard stays, and "Change something…" tells the session to
go on.

### Catch me up

Open a session that you have not looked at for a day or more, and that finished turns since, and a
strip says "5 turns since you were last here" and offers **Catch me up**. That makes a film of only
those turns, as long as your settings say. The tab has the same as "What I missed".

## Voices and the Gemini key

| Voice | What it is |
|---|---|
| Gemini | Google's narrator. It needs a key, and reads the narration on Google's computers |
| This computer's voice | The voice of Windows or macOS. Nothing leaves the computer |
| None | Text and music |

Gemini needs a key of your own. Google gives them free, with a limit for each day, of which a longer
film uses more:

1. Open **Settings › Integrations › Show me how**. "Add a key" in the tab leads there.
2. Press **Open Google AI Studio** and make a key.
3. Paste it and press **Save**. Glasscode asks Gemini once whether the key is good.

The key is kept in the Windows Credential Manager or the macOS keychain, never in a file, and no
command prints it. One key serves every project. Glasscode never uses a key from your shell's
environment. Without a key, films use this computer's voice. **Change** puts another key in the
place of the one that is saved, and **Remove** takes it away.

When Gemini cannot record, because there is no network or the day's free requests are used up, no
film is made. The tab says why and offers "Use this computer's voice".

The same card holds what a new film starts with: voice, narrator, length, captions, music, and
"Storyboard first". Only you can change the voice and the storyboard setting; an agent
cannot.

## The Films page

**Films** in the rail lists every film on this computer, newest first, with its picture, length,
project and date. A click on a film plays it. Search looks in the title, the request and what the
film teaches. The "…" menu of a film shows it in its folder, copies its path, saves a copy, opens its
session, or deletes it.

A film of the same subject and the same request replaces the earlier one. Films live in
`~/.glasscode/videos/`. Removing Glasscode's data removes them, so save a copy of one you want to
keep.

For a pull request there is also a compact file when the film is over 10 MB. "Copy path of the
compact file" gives the one to drag into GitHub. Glasscode never posts a film itself.

## The commands

| Command | Does |
|---|---|
| `glasscode video make "how the cache forgets"` | starts a session that makes a film about a topic |
| `glasscode video make --session <s>` | … about a session (`this` is the one the command runs in) |
| `glasscode video make --session <s> --since last-seen` | … about what you missed there |
| `glasscode video make --pr 412` | … about a pull request |
| `glasscode video list` | the films on this computer |
| `glasscode video open <film>` | plays one; `--folder` shows its file |
| `glasscode video delete <film>` | deletes one; only you can |
| `glasscode video check` | whether Node.js, the film engine, ffmpeg and the key are there |

`video make` also takes `--project`, `--agent claude|codex`, `--length`, `--tone`,
`--voice gemini|system|none`, `--storyboard-first` and `--open`. From a terminal outside Glasscode
it waits for your OK in Today, as every command does that starts a session.

`video guide`, `lint`, `preview` and `render` are what the agent uses to write and make the film.
`render` takes minutes: `--detach` answers at once with a number, `glasscode wait <number>` says how
far it is, and `glasscode cancel <number>` stops it. `glasscode help` lists everything.

## What is fetched on first use

Films need **Node.js 20.9 or newer**, which you install yourself from nodejs.org. Without it the tab
says so, and Make stays off until you have installed it and started Glasscode again.

The first film fetches the rest, once, into `~/.glasscode/show-me-how/`:

| What | From | Checked |
|---|---|---|
| The film engine, [show-me-how](https://github.com/ShahriarBijoy/show-me-how) | GitHub | one fixed version, by its SHA-256 |
| The engine's packages | npm | the versions and checksums in the engine's lock file |
| ffmpeg 6.1.1, about 30 MB | GitHub (`eugeneware/ffmpeg-static`) | by its SHA-256 |

ffmpeg is fetched only when the `ffmpeg` on your PATH is missing or cannot write H.264. On Windows on
ARM there is none to fetch, so install ffmpeg yourself there.

## What leaves your computer

- **With the Gemini voice**, the narration text goes to Google, with your key. The pictures, the code
  and the film do not.
- **With this computer's voice or none**, making the film sends nothing.
- **The agent that writes it** is your Claude or Codex session. What it reads goes to its maker, as in
  every session: for a film of a session, and for a topic you ask about in one, that is a summary of
  your messages, the agent's replies and the diff. Glasscode writes that summary without a model and
  takes out the secrets it recognises.
- **A project that "stays on this computer"** never uses Gemini.
- **First use** fetches the files above. Saving a key asks Google once whether it is good.

## What is not there yet

- Sessions on your server have no films, and a film session cannot move to the server.
- Only Windows has been tried. The code for macOS and Linux is written, but nobody has compiled or
  run it.
- No film has been read by Gemini yet, because nobody has tried it with a real key.
- Glasscode does not post a film on a pull request or anywhere else.
- Agents ask before they start in a repository they do not know ("trust this folder?"). Codex also
  asks about hooks it has not seen, and Claude about an MCP server it finds in the project. A film's
  session waits for those answers too; when Chat shows no buttons for one, answer it in the Terminal
  view.

The reasons behind all this are in [show-me-how-design.md](show-me-how-design.md).
