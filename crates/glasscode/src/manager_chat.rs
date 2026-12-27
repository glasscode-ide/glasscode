//! The manager's chat with the engine at v2 (M52.1; ux-3, ux-4, ux-9, ux-16, ux-18, ux-20): one
//! conversation, the conversation store's (M43), answered by the chat lane's brain (M51), shown in
//! one thread component: in the assistant's panel (a tab of Today's right panel, and over the
//! window on the other pages) and under the Today box.
//!
//! - **The data path.** Every way to ask (the typed box, a Try phrase, the voice, `glasscode
//!   manager ask`) goes through `mtick_ask`, which at v2 comes here. Answers from code come back at
//!   once (v1's quick answers, "what can you do?" from the registry); anything else goes to the
//!   chat lane, on a thread of its own that owns the brain. A message sent while it answers is
//!   queued, shown as such, and goes next; Stop ends the answer, which stays, marked stopped.
//! - **One writer.** Every post goes through one thread that loads the conversation, writes, and
//!   hands the new state to the window; it also loads it again when another writer (a wake, a
//!   card) changed the files. Streaming text stays in memory until the answer ends.
//! - **The brain's conversation** is the newest rollover link's, loaded again after a restart; a
//!   fresh one starts from a summary on a new day, after an idle spell or past a size (D8).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, Role, SharedString, Window, div, prelude::*, relative};
use glasscode_core::caller::Lane;
use glasscode_core::model::AgentKind;
use glasscode_core::conversation::{Author, Conversation, Draft, Item, Kind, Ref, Stream};
use glasscode_core::runtime::chat::{self, Caps, ChatQueue, ChipTarget, Next, Queued, StartMode};
use glasscode_core::runtime::lanes::{ChatLane, Rolled};
use glasscode_core::runtime::{BrainSpec, Host, Ledger, Outcome, TurnEnd, Update};
use glasscode_core::store::Store as _;
use glasscode_core::words::WordsId;

use crate::theme;
use crate::workspace::Workspace;

/// What the chat keeps between frames.
#[derive(Default)]
pub struct ChatUi {
    /// The conversation as it was last loaded.
    pub conversation: Conversation,
    /// Its items in order, without summaries and rollover links: what the threads draw (sorted once
    /// when it arrives, not each frame).
    pub items: Vec<Item>,
    /// Whether the chat's brain can be started, and why not (read when the settings change).
    ready: Option<Result<(), String>>,
    /// The answer being written, if one is.
    pub turn: Option<Turn>,
    pub queue: ChatQueue,
    worker: Option<mpsc::Sender<Job>>,
    writer: Option<mpsc::Sender<Write>>,
    /// The chat over the window (ux-3): open, its box, and the newest item seen while it was.
    pub overlay: bool,
    pub(crate) overlay_input: Option<gpui::Entity<crate::text_input::TextInput>>,
    /// The newest item seen (none until the conversation first arrives: then all of it is).
    seen_ms: Option<u64>,
    /// The topic the panel's thread on Today shows (none: all of them).
    pub topic: Option<glasscode_core::conversation::TopicId>,
    /// When the person last sent a message (the 30 s in which the chat may move the window).
    pub last_person_ms: Option<u64>,
    /// The person took the "About: …" chip off: the next message goes without where they are.
    pub focus_off: bool,
    /// Why the brain cannot answer, after its last turn (ux-15); none while it can.
    pub failure: Option<chat::Failure>,
    /// Whose failure that is: the manager's own agent, or the other one asked instead.
    failure_agent: Option<AgentKind>,
    /// The Codex brain's tool check found tools Glasscode cannot switch off, in this run: Settings
    /// › Manager says Codex cannot be the brain (`runtime::codex::BRAIN_BLOCKED`).
    pub codex_tools_refused: bool,
    /// The questions held until the limit resets (`manager/held.json`), read once.
    held: Option<chat::HeldFile>,
    /// The other agent's chat thread, started when the person first asks it instead (ux-15).
    other_worker: Option<(AgentKind, mpsc::Sender<Job>)>,
    /// The other agent the failure line offers, looked for when the failure came (none: not
    /// installed, no way out of this failure, or a project the manager's account alone may read).
    other_offer: Option<AgentKind>,
    /// The last question no answer came to and that is not held (the other agent's to answer).
    unanswered: Option<Asked>,
    /// The last question sent to the brain, for "Try again".
    last_question: Option<(String, Option<WordsId>)>,
    /// The Undo of each action line, by its key, while this app runs (ux-14).
    pub undos: std::collections::HashMap<String, chat::UndoEntry>,
    /// Text the person attached to the next message (the "+ N selected lines" chip, ux-5).
    pub attached: Option<chat::Attached>,
    /// The "/" or "@" menu of the box being typed in, and that box (ux-18).
    pub menu: Vec<chat::Suggestion>,
    menu_for: Option<gpui::Entity<crate::text_input::TextInput>>,
    /// A queued message being edited in a box (Enter saves it in its place).
    pub editing: Option<u64>,
    /// Long answers opened with "Read more" in the small surfaces (ux-20).
    pub expanded: std::collections::HashSet<glasscode_core::conversation::ItemId>,
    /// Runs of action lines opened ("3 actions ▾"), by their first line.
    pub open_runs: std::collections::HashSet<glasscode_core::conversation::ItemId>,
    /// The line of the "/" or "@" menu Up and Down are on (none: the person has not moved in it;
    /// Enter then sends what is typed).
    pub menu_at: Option<usize>,
    /// The last question was asked from the Today box: its exchange shows under it.
    pub today_asked: bool,
    /// The start box's placeholder as last set.
    pub placeholder: Option<String>,
    /// Where the person is when they ask from their glasses (G07): the block that goes before the
    /// question in place of the window's snapshot, set by the device door for its question.
    pub device_focus: Option<String>,
    /// The topics with something in them, newest first: (id, title). Made when the conversation
    /// arrives, not each frame.
    topics: Vec<(glasscode_core::conversation::TopicId, String)>,
    /// Debug builds, a screen check (`GLASSCODE_DEBUG_TODAY=chat`): a made-up answer comes to
    /// what is sent, in place of the brain's (`chat_debug_sample`).
    debug_sample: bool,
}

/// The answer being written.
pub struct Turn {
    /// What it said so far.
    pub text: String,
    /// What it is doing (its last tool call).
    pub activity: Option<String>,
    pub caps: Caps,
    stop: Option<Arc<AtomicBool>>,
    pub stopping: bool,
    on_answer: Option<OnAnswer>,
    voice: bool,
    /// It answers the person's own message (not a command's question): only then may it move the
    /// window (ux-5).
    pub for_person: bool,
    /// When it was sent, and when its first text came (the time budget, ux-m3).
    sent: std::time::Instant,
    first_text_ms: Option<u64>,
    /// The agent that answers it, and the question (held when the limit is used up).
    agent: AgentKind,
    question: Asked,
}

impl Turn {
    /// How long it has been working, in seconds.
    pub fn running_secs(&self) -> u64 {
        self.sent.elapsed().as_secs()
    }
}

/// A question as the person asked it, and the turn's text as it went to the brain (where they were
/// then, what they attached: ux-5), so a held or re-asked one goes as it was.
#[derive(Clone, Debug)]
struct Asked {
    text: String,
    words: Option<WordsId>,
    composed: String,
}

/// What the chat's thread is asked.
enum Job {
    Ask { text: String, since: String, next: Next },
}

/// What the chat's thread tells the window.
enum Event {
    /// The running turn's Stop.
    Stop(Arc<AtomicBool>),
    Text(String),
    Tool(String),
    /// A fresh brain conversation began (the first, or after a summary).
    /// `agent`: whose conversation it is (kept with the link: the chat resumes only its own).
    Began { brain: String, agent: AgentKind, rolled: Option<Rolled> },
    /// The turn's end, and the brain's state after it (`chat::failure_of`).
    Done(Result<Outcome, (String, chat::Failure)>, Option<glasscode_core::runtime::BrainHealth>),
}

/// A change for the one writer of the conversation.
type Write = Box<dyn FnOnce(&mut Conversation) + Send>;

/// How often the writer looks for changes another writer made.
const WATCH: Duration = Duration::from_secs(2);

/// The newest change of the conversation's files.
fn changed_at() -> Option<SystemTime> {
    std::fs::read_dir(glasscode_core::conversation::dir()).ok()?.filter_map(|entry| entry.ok()?.metadata().ok()?.modified().ok()).max()
}


/// Called with the manager's answer to a question, or why there is none.
pub type OnAnswer = Box<dyn FnOnce(&mut Workspace, Result<String, String>, &mut Context<Workspace>)>;

impl Workspace {
    /// Start the conversation's writer and watcher (with the v2 engine), once.
    pub(crate) fn chat_start(&mut self, cx: &mut Context<Self>) {
        if self.mchat.writer.is_some() {
            return;
        }
        let (writes, queue) = mpsc::channel::<Write>();
        let (loaded, arrivals) = async_channel::unbounded::<Conversation>();
        let _ = std::thread::Builder::new().name("manager-chat-store".into()).spawn(move || {
            let mut seen = changed_at();
            if loaded.send_blocking(Conversation::load()).is_err() {
                return;
            }
            loop {
                match queue.recv_timeout(WATCH) {
                    Ok(write) => {
                        let mut conversation = Conversation::load();
                        write(&mut conversation);
                        seen = changed_at();
                        if loaded.send_blocking(conversation).is_err() {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let now = changed_at();
                        if now != seen {
                            seen = now;
                            if loaded.send_blocking(Conversation::load()).is_err() {
                                return;
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(conversation) = arrivals.recv().await {
                if this.update(cx, |ws, cx| {
                    ws.mchat.items = conversation.items().into_iter().filter(|item| !matches!(item.kind, Kind::Summary { .. } | Kind::Rollover { .. })).cloned().collect();
                    let mut topics: Vec<(glasscode_core::conversation::TopicId, String, u64)> = conversation
                        .topics()
                        .into_iter()
                        .map(|topic| (topic.id.clone(), topic.title.clone(), conversation.topic_items(&topic.id).iter().map(|item| item.posted.wall_ms).max().unwrap_or(0)))
                        .filter(|(_, _, last)| *last > 0)
                        .collect();
                    topics.sort_by(|a, b| b.2.cmp(&a.2));
                    ws.mchat.topics = topics.into_iter().map(|(id, title, _)| (id, title)).collect();
                    ws.mchat.conversation = conversation;
                    // What was there when the app started, and what arrives while the chat is
                    // open or its page is shown, is seen.
                    if ws.mchat.seen_ms.is_none() || ws.assistant_shows() {
                        ws.mchat.seen_ms = Some(newest_ms(&ws.mchat.conversation));
                    }
                    ws.manager.page.chat_scroll.scroll_to_bottom();
                    cx.notify();
                })
                .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        self.mchat.writer = Some(writes);
    }

    /// A line Glasscode says in the conversation (v1's rounds and `manager say` at v2).
    pub(crate) fn chat_post_line(&mut self, system: bool, text: String) {
        let refs = self.chat_refs(&text);
        let kind = if system { Kind::System } else { Kind::Manager { state: Stream::Done } };
        self.chat_post(Draft { author: Author::App, kind, text, refs, topic: None });
    }

    /// Post an item, through the one writer.
    fn chat_post(&mut self, draft: Draft) {
        self.chat_write(Box::new(move |conversation| {
            if let Err(err) = conversation.post(draft) {
                log::warn!("manager: a line of the conversation could not be kept: {err}");
            }
        }));
    }

    fn chat_write(&mut self, write: Write) {
        if let Some(writer) = &self.mchat.writer
            && writer.send(write).is_ok()
        {
            return;
        }
        log::warn!("manager: the conversation's writer is not running; a line was not kept");
    }

    /// The references a text makes, for its topic.
    fn chat_refs(&self, text: &str) -> Vec<Ref> {
        let (sessions, repos) = self.chat_known();
        chat::chips_from_references(text, &sessions, &repos)
            .into_iter()
            .map(|chip| match chip.target {
                ChipTarget::Session(id) => Ref::Session(id),
                ChipTarget::Pr { repo, number } => Ref::pr(&repo, number),
            })
            .collect()
    }

    /// The sessions (id, title) and the repositories the chips can name.
    fn chat_known(&self) -> (Vec<(String, String)>, Vec<String>) {
        let sessions = self.state.sessions.iter().map(|s| (s.id.clone(), s.title.clone())).collect();
        let mut repos: Vec<String> = self.prs.map.values().filter_map(|s| s.repo.clone()).collect();
        repos.sort();
        repos.dedup();
        (sessions, repos)
    }

    /// A line the manager says from code (no brain): kept, shown, spoken when the voice is on.
    pub(crate) fn chat_say_from_code(&mut self, text: String, voice: bool, cx: &mut Context<Self>) {
        let refs = self.chat_refs(&text);
        self.chat_post(Draft { author: Author::App, kind: Kind::Manager { state: Stream::Done }, text: text.clone(), refs, topic: None });
        let _ = voice;
        self.manager_caption(&text, true, cx);
    }

    /// A question to the manager with the v2 engine (`mtick_ask` comes here). `words`: the
    /// person's words record, when it was typed or said in one of the app's boxes; none for a
    /// question from a command (`asker` says whose).
    pub(crate) fn chat_ask(&mut self, text: String, words: Option<WordsId>, asker: Option<String>, voice: bool, on_answer: Option<OnAnswer>, cx: &mut Context<Self>) {
        self.chat_start(cx);
        // Typed in the topic "Moving in" while a question waits: the answer to it (M54), posted
        // beside it there, not a question for the brain.
        if asker.is_none()
            && on_answer.is_none()
            && let Some(id) = &words
            && self.move_in_chat_answer(id, cx)
        {
            cx.notify();
            return;
        }
        // The person's message opens the 30 s in which the chat may move the window (ux-5).
        if asker.is_none() {
            self.mchat.last_person_ms = Some(glasscode_core::clock::now_ms());
        }
        // "What did you do this week?": from the effect ledger, read off the main thread (ux-22).
        if chat::asks_week(&text) {
            self.chat_post_question(&text, words, asker.as_deref());
            let task = cx.background_spawn(async { glasscode_core::effects::load().map(|ledger| ledger.records.into_values().collect::<Vec<_>>()) });
            cx.spawn(async move |this, cx| {
                let records = task.await;
                let _ = this.update(cx, |ws, cx| {
                    let say = match records {
                        Ok(records) => chat::week_account(&records, glasscode_core::clock::now_ms()),
                        Err(err) => format!("The effect ledger could not be read ({err}), so I cannot say what ran this week."),
                    };
                    ws.chat_say_from_code(say.clone(), voice, cx);
                    if let Some(on_answer) = on_answer {
                        on_answer(ws, Ok(say), cx);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        // Answers from code, at once (M56.2: on v2's own stores; nothing asks v1's harness).
        let quick = glasscode_core::runtime::quick::asked(&self.state.manager, &text);
        // Memory ("remember that …", "forget …", "what do you remember …"): the person's own,
        // in memstore, off the main thread. A command's goes to the brain, whose memory tools
        // keep their own rules.
        if let Some(memory_ask) = quick.clone().filter(|q| q.is_memory() && asker.is_none()) {
            self.chat_post_question(&text, words.clone(), None);
            let words = words.clone();
            let task = cx.background_spawn(async move {
                use glasscode_core::runtime::quick::{self as q, Asked};
                let memory = glasscode_core::memstore::Memory::open();
                match memory_ask {
                    Asked::Recall(topic) => q::recall(&memory, topic.as_deref()),
                    // Forgetting lets go of what the person said: never from a device's words (G06,
                    // tier 2), which a misheard sentence can make.
                    Asked::Forget(what) => match words.as_ref().and_then(glasscode_core::words::find) {
                        Some(record) if matches!(record.origin, glasscode_core::words::Origin::Device(_)) => format!("Forgetting needs your own typed words: write it in the Manager chat on your {}.", crate::platform::computer()),
                        _ => q::forget(&memory, &what),
                    },
                    Asked::Remember(fact) => match words.as_ref().and_then(glasscode_core::words::find) {
                        Some(record) => q::remember(&memory, &record, &fact),
                        None => "Your words were not recorded, so I kept nothing; say it again in the chat.".to_string(),
                    },
                    _ => String::new(),
                }
            });
            cx.spawn(async move |this, cx| {
                let say = task.await;
                let _ = this.update(cx, |ws, cx| {
                    ws.chat_say_from_code(say.clone(), voice, cx);
                    if let Some(on_answer) = on_answer {
                        on_answer(ws, Ok(say), cx);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let snap = self.v2_snapshot();
        let now = glasscode_core::model::now();
        let from_code = match quick {
            // "Done with #1111": the work ledger's follow-up (M56.2).
            Some(glasscode_core::runtime::quick::Asked::Close { number, drop }) => Some((
                self.follow_ups_edit(|list| glasscode_core::runtime::quick::close(list, number, drop, now)).unwrap_or_else(|| "The follow-ups are not read yet; ask again in a moment.".to_string()),
                Vec::new(),
            )),
            Some(asked) if !asked.is_memory() => {
                let settings = self.state.manager.clone();
                glasscode_core::runtime::quick::answer(&asked, &settings, &self.v2_brief_data(), &snap, now).map(|answer| (answer.say, answer.actions))
            }
            _ if chat::asks_capabilities(&text) => Some((chat::capabilities_answer(&self.state.manager.name), Vec::new())),
            // M33.1: what it cannot do, printed from the inventory (design section 11).
            _ if chat::asks_limits(&text) => Some((format!("Here is what {} cannot do, by screen: what only you do, and what waits for a later version.\n\n{}", self.state.manager.name, crate::capabilities::cannot_do()), Vec::new())),
            _ => None,
        };
        if let Some((say, actions)) = from_code {
            self.chat_post_question(&text, words, asker.as_deref());
            self.chat_say_from_code(say.clone(), voice, cx);
            let actions = actions.into_iter().filter(|a| !matches!(a, glasscode_core::manager::Action::Say { text, .. } if text.trim() == say.trim())).collect();
            self.v2_apply(actions, cx);
            if let Some(on_answer) = on_answer {
                on_answer(self, Ok(say), cx);
            }
            cx.notify();
            return;
        }
        // While it answers, the next waits, shown as queued (ux-9); a command's question is not
        // queued behind the person's: it waits for its answer.
        if self.mchat.turn.is_some() || !self.mchat.queue.is_empty() {
            if on_answer.is_none() {
                self.mchat.queue.push(text, words);
                cx.notify();
                return;
            }
            if let Some(on_answer) = on_answer {
                on_answer(self, Err(format!("{} is answering another question; ask again in a moment.", self.state.manager.name)), cx);
            }
            return;
        }
        self.chat_send_now(Queued { id: 0, text, words }, asker, voice, on_answer, cx);
    }

    /// When the person sent the message the chat answers now: none while it answers a command's
    /// question (found in the journey run: a program's "go to …" sent within 30 s of the person's
    /// own message moved the window).
    pub(crate) fn chat_person_asked_ms(&self) -> Option<u64> {
        // A question from the glasses moves the Mac's window only while the person was at the Mac
        // a moment ago, or asked to see it there (O8); otherwise a move is a "Show me" chip.
        if self.door.asking().is_some_and(|(_, window_moves)| !window_moves) {
            return None;
        }
        self.mchat.turn.as_ref().filter(|turn| turn.for_person).and(self.mchat.last_person_ms)
    }

    /// The question as the conversation keeps it: the person's message, or Glasscode's line that
    /// says who asked.
    fn chat_post_question(&mut self, text: &str, words: Option<WordsId>, asker: Option<&str>) {
        let refs = self.chat_refs(text);
        let draft = match (words, asker) {
            (Some(words), None) => Draft { author: Author::Person, kind: Kind::You { words, reply_to: None }, text: text.to_string(), refs, topic: None },
            (_, asker) => Draft { author: Author::App, kind: Kind::System, text: format!("{} asked: {text}", asker.unwrap_or("A program")), refs, topic: None },
        };
        self.chat_post(draft);
    }

    /// Send a message to the chat's brain now.
    fn chat_send_now(&mut self, message: Queued, asker: Option<String>, voice: bool, on_answer: Option<OnAnswer>, cx: &mut Context<Self>) {
        let agent = self.state.manager.brain;
        self.chat_send_to(message, asker, voice, on_answer, None, agent, cx);
    }

    /// Send a message to a chat brain: the manager's own agent, or the other one the person asked
    /// instead (ux-15). `composed`: the turn's text from when it was first asked (a held or
    /// re-asked question, already posted); none: posted now, with where the person is now.
    #[allow(clippy::too_many_arguments)]
    fn chat_send_to(&mut self, message: Queued, asker: Option<String>, voice: bool, on_answer: Option<OnAnswer>, composed: Option<String>, agent: AgentKind, cx: &mut Context<Self>) {
        if composed.is_none() {
            self.chat_post_question(&message.text, message.words.clone(), asker.as_deref());
        }
        // The manager works from the server now (M57): its chat lane there answers what is in the
        // conversation; the question goes with the next sync and the answer comes back the same way.
        if self.server.config.is_some() && !self.home_here() {
            if let Some(on_answer) = on_answer {
                on_answer(self, Err(format!("{} works from {} now: the answer comes in the conversation.", self.state.manager.name, self.server.name())), cx);
            }
            cx.notify();
            return;
        }
        let now = glasscode_core::clock::now_ms();
        let composed = match composed {
            Some(composed) => composed,
            None => {
                // Where the person is as they send it goes with it (ux-5): names and ids from
                // `ui.state`, never text from the screen. A command's question comes from away.
                let focus = match self.mchat.device_focus.take() {
                    Some(block) => Some(block),
                    None => self.chat_focus(asker.is_some(), now, cx),
                };
                let mut text = match focus {
                    Some(block) => format!("{block}\n\n{}", message.text),
                    None => message.text.clone(),
                };
                // What the person attached with the chip (ux-5), as data after their words.
                if asker.is_none()
                    && let Some(attached) = self.mchat.attached.take()
                {
                    text = format!("{text}\n\n{}", attached.block());
                }
                self.mchat.focus_off = false;
                text
            }
        };
        let question = Asked { text: message.text.clone(), words: message.words.clone(), composed };
        self.mchat.last_question = Some((message.text.clone(), message.words.clone()));
        // While the limit is used up, a question to the manager's own agent waits with the held
        // ones, said so, and goes when it resets: no turn is spent on a plan that refuses (ux-15).
        // Whatever is queued behind it waits with it.
        if agent == self.state.manager.brain
            && let Some((until, known)) = self.chat_holding((now / 1000) as i64)
        {
            self.chat_hold_question(question, until, known, on_answer, cx);
            if let Some(next) = self.mchat.queue.take_next() {
                self.chat_send_now(next, None, false, None, cx);
            }
            cx.notify();
            return;
        }
        let text = question.composed.clone();
        let caps = Caps::of(agent);
        // A screen check with a made-up conversation: a made-up answer, and no brain.
        if cfg!(debug_assertions) && self.mchat.debug_sample {
            return self.chat_debug_answer(question, agent, caps, cx);
        }
        let refusal = match self.chat_worker(agent, cx) {
            Ok(worker) => {
                // The other agent starts a conversation of its own: the store's names the manager's.
                let next = if agent == self.state.manager.brain { chat::next_conversation(&self.mchat.conversation, now, agent) } else { Next::First };
                let job = Job::Ask { text, since: chat::since_text(&self.mchat.conversation), next };
                worker.send(job).err().map(|_| "the manager's brain stopped; ask again".to_string())
            }
            Err(why) => Some(why),
        };
        if let Some(why) = refusal {
            self.chat_post(Draft { author: Author::App, kind: Kind::Error, text: why.clone(), refs: Vec::new(), topic: None });
            if let Some(on_answer) = on_answer {
                on_answer(self, Err(why), cx);
            }
            cx.notify();
            return;
        }
        self.manager.thinking = true;
        self.mchat.turn = Some(Turn { text: String::new(), activity: None, caps, stop: None, stopping: false, on_answer, voice, for_person: asker.is_none(), sent: std::time::Instant::now(), first_text_ms: None, agent, question });
        cx.notify();
    }

    /// The snapshot of where the person is, as a block for the brain's turn (none when they took
    /// the chip off). From away (a command), "here" is the last session they had open.
    pub(crate) fn chat_focus(&self, away: bool, now: u64, cx: &Context<Self>) -> Option<String> {
        if self.mchat.focus_off {
            return None;
        }
        let mut state = crate::ops_v2::state_of(&self.ui_seen(cx));
        if away && let Some(session) = self.state.active_session.as_deref().and_then(|id| self.state.session(id)) {
            state["session"] = serde_json::json!({ "id": session.id, "title": self.session_title(session) });
        }
        let surface = if away { chat::Surface::Away } else { chat::Surface::Mac };
        Some(chat::UiSnapshot::from_state(&state, surface, now).block())
    }

    /// What the "About: …" chip above a chat box says (none when nothing is open to be about).
    pub(crate) fn chat_about(&self) -> Option<String> {
        if self.mchat.focus_off {
            return None;
        }
        match self.view {
            crate::shell::View::Sessions => self.active_session().map(|s| format!("About: the session “{}”", self.session_title(s))),
            // On Today the panel is part of the page: it is about nothing but the day.
            crate::shell::View::Today | crate::shell::View::FirstRun => None,
            view => Some(format!("About: {}", crate::capabilities::Place::View(view).name())),
        }
    }

    /// The chat's thread for an agent, started with the first question that needs it: the
    /// manager's own, or the other one asked instead (its own thread, which never links its
    /// conversation into the store's: that stays the manager's own agent's).
    fn chat_worker(&mut self, agent: AgentKind, cx: &mut Context<Self>) -> Result<mpsc::Sender<Job>, String> {
        let own = agent == self.state.manager.brain;
        if own && let Some(worker) = &self.mchat.worker {
            return Ok(worker.clone());
        }
        if !own
            && let Some((started, worker)) = &self.mchat.other_worker
            && *started == agent
        {
            return Ok(worker.clone());
        }
        // A screen check (`GLASSCODE_DEBUG_NO_AGENTS`, debug builds) never starts Claude or Codex.
        if crate::workspace::no_agents() {
            return Err("its agent does not start in this test copy (GLASSCODE_DEBUG_NO_AGENTS is set)".into());
        }
        let host = self.brain_host.clone().ok_or("the manager's brain runs with the v2 engine only")?;
        let spec = self.brain_spec_for(Lane::Chat, None, agent).ok_or_else(|| if own { format!("{} is not installed: Settings › Manager chooses the agent that thinks for it.", agent.name()) } else { format!("{} is not installed, so it cannot answer instead.", agent.name()) })?;
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (events, arrivals) = async_channel::unbounded::<Event>();
        let (hold, locks) = (self.lanes.hold.clone(), self.lanes.locks.clone());
        std::thread::Builder::new().name("manager-chat".into()).spawn(move || chat_thread(inbox, events, host, spec, hold, locks, own)).map_err(|e| format!("the manager's brain could not start ({e})"))?;
        cx.spawn(async move |this, cx| {
            while let Ok(event) = arrivals.recv().await {
                if this.update(cx, |ws, cx| ws.chat_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        if own {
            self.mchat.worker = Some(jobs.clone());
        } else {
            self.mchat.other_worker = Some((agent, jobs.clone()));
        }
        Ok(jobs)
    }

    /// The chat's brain starts again with the manager's settings (its agent, account or model
    /// changed): the next question starts it.
    pub(crate) fn chat_restart(&mut self) {
        self.mchat.worker = None;
        self.mchat.other_worker = None;
        // Another agent thinks for it now: the old one's failure line goes (its held questions are
        // due at once: they waited for that agent's limit, `Held::is_for`).
        if self.mchat.failure_agent.is_some_and(|a| a != self.state.manager.brain) {
            self.mchat.failure = None;
            self.mchat.failure_agent = None;
            self.mchat.other_offer = None;
        }
        let agent = self.state.manager.brain;
        let found = glasscode_core::agents::resolve_program(if agent == glasscode_core::model::AgentKind::Codex { "codex" } else { "claude" }, &self.env).is_some();
        self.mchat.ready = Some(if found || crate::workspace::no_agents() { Ok(()) } else { Err(format!("{} is not installed", agent.name())) });
    }

    fn chat_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Stop(handle) => {
                if let Some(turn) = &mut self.mchat.turn {
                    // A Stop pressed before the turn began is for it.
                    if turn.stopping {
                        handle.store(true, Ordering::SeqCst);
                    }
                    turn.stop = Some(handle);
                }
            }
            Event::Text(text) => {
                if let Some(turn) = &mut self.mchat.turn {
                    turn.text.push_str(&text);
                    turn.activity = None;
                    turn.first_text_ms.get_or_insert(turn.sent.elapsed().as_millis() as u64);
                }
                self.manager.page.chat_scroll.scroll_to_bottom();
            }
            Event::Tool(name) => {
                if let Some(turn) = &mut self.mchat.turn {
                    turn.activity = Some(chat::activity_line(&name));
                }
            }
            Event::Began { brain, agent, rolled } => self.chat_write(Box::new(move |conversation| {
                let linked = match &rolled {
                    Some(rolled) => glasscode_core::runtime::lanes::link_rollover(conversation, &Rolled { to: Some(brain.clone()), ..rolled.clone() }, agent, None).map(drop),
                    None => conversation.roll_over(&brain, Some(agent), None, None).map(drop),
                };
                if let Err(err) = linked {
                    log::warn!("manager: the brain's new conversation could not be linked: {err}");
                }
            })),
            Event::Done(result, health) => self.chat_done(result, health, cx),
        }
        cx.notify();
    }

    fn chat_done(&mut self, result: Result<Outcome, (String, chat::Failure)>, health: Option<glasscode_core::runtime::BrainHealth>, cx: &mut Context<Self>) {
        let Some(turn) = self.mchat.turn.take() else { return };
        self.manager.thinking = false;
        // Why it cannot answer, shown before the person types again (ux-15); gone once it answers.
        // An answer from the other agent leaves the manager's own agent's line as it was: that one
        // is still out.
        let failure = match &result {
            Ok(Outcome { end: TurnEnd::Answered(_), .. }) => None,
            Ok(Outcome { end: TurnEnd::Failed(why), .. }) => chat::failure_of(health.as_ref(), Some(why)),
            Ok(_) => chat::failure_of(health.as_ref(), None),
            Err((_, failure)) => Some(failure.clone()),
        };
        if turn.agent == AgentKind::Codex && matches!(health, Some(glasscode_core::runtime::BrainHealth::ToolListWrong { ref extra, .. }) if !extra.is_empty()) {
            self.mchat.codex_tools_refused = true;
        }
        if turn.agent == self.state.manager.brain || failure.is_some() {
            self.mchat.failure = failure;
            self.mchat.failure_agent = Some(turn.agent);
        }
        // The time budget, measured (ux-m3).
        let ended = match &result {
            Ok(Outcome { end: TurnEnd::Answered(_), .. }) => "answered",
            Ok(Outcome { end: TurnEnd::Stopped, .. }) => "stopped",
            _ => "failed",
        };
        glasscode_core::journal::append(chat::turn_event(turn.first_text_ms, turn.sent.elapsed().as_millis() as u64, ended, turn.agent));
        // The plan's limit is used up: the question waits for it to reset and is asked again then,
        // by itself (ux-15). The person hears when, in place of the error.
        let now_s = (glasscode_core::clock::now_ms() / 1000) as i64;
        // A question the other agent could not answer either goes back with the held ones.
        let hold = match &result {
            Ok(Outcome { end: TurnEnd::Answered(_) | TurnEnd::Stopped, .. }) => None,
            _ if turn.agent == self.state.manager.brain => self.mchat.failure.as_ref().and_then(|failure| chat::hold_until(failure, now_s)),
            _ => self.chat_holding(now_s),
        };
        self.chat_note_other();
        if let Some((until, known)) = hold {
            self.chat_hold_question(turn.question.clone(), until, known, turn.on_answer, cx);
            if let Some(next) = self.mchat.queue.take_next() {
                self.chat_send_now(next, None, false, None, cx);
            }
            return;
        }
        // An answer clears the question left unanswered; a failure (not held) leaves this one so,
        // for the other agent to answer.
        match &result {
            Ok(Outcome { end: TurnEnd::Answered(_), .. }) => self.mchat.unanswered = None,
            Ok(Outcome { end: TurnEnd::Stopped, .. }) => {}
            _ => self.mchat.unanswered = Some(turn.question.clone()),
        }
        let result = result.map_err(|(why, _)| why);
        let answer = match result {
            Ok(Outcome { end: TurnEnd::Answered(text), .. }) => {
                let refs = self.chat_refs(&text);
                self.chat_post(Draft { author: Author::Chat, kind: Kind::Manager { state: Stream::Done }, text: text.clone(), refs, topic: None });
                // Said as v1 said its answers: in the caption, and aloud when the voice is on.
                let _ = turn.voice;
                self.manager_caption(&text, true, cx);
                Ok(text)
            }
            Ok(Outcome { end: TurnEnd::Stopped, .. }) => {
                let text = if turn.text.trim().is_empty() { "(stopped before it said anything)".to_string() } else { turn.text.clone() };
                self.chat_post(Draft { author: Author::Chat, kind: Kind::Manager { state: Stream::Stopped }, text, refs: Vec::new(), topic: None });
                Err("stopped".to_string())
            }
            Ok(Outcome { end: TurnEnd::Failed(why), .. }) => {
                let text = format!("The answer did not come: {why}.");
                self.chat_post(Draft { author: Author::App, kind: Kind::Error, text: text.clone(), refs: Vec::new(), topic: None });
                // Who asked from a command or by voice hears why in the person's words (M52.2's
                // failure states), as the chat's own line above its box says it: "signed out, sign
                // in again", not the CLI's "Please run /login".
                match self.mchat.failure.as_ref() {
                    Some(failure) => Err(chat::failure_view(failure, turn.agent).sentence),
                    None => Err(why),
                }
            }
            Err(why) => {
                self.chat_post(Draft { author: Author::App, kind: Kind::Error, text: why.clone(), refs: Vec::new(), topic: None });
                Err(why)
            }
        };
        if let Some(on_answer) = turn.on_answer {
            on_answer(self, answer, cx);
        }
        // The next queued message goes now.
        if let Some(next) = self.mchat.queue.take_next() {
            self.chat_send_now(next, None, false, None, cx);
        }
    }

    /// Above a chat box: its "/" or "@" menu, the chip of attached text, and the editing note.
    pub(crate) fn render_chat_box_extras(&self, input: Option<&gpui::Entity<crate::text_input::TextInput>>, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu_here = input.is_some_and(|input| self.mchat.menu_for.as_ref() == Some(input)) && !self.mchat.menu.is_empty();
        let attached = self.mchat.attached.clone();
        let editing = self.mchat.editing.is_some();
        if !menu_here && attached.is_none() && !editing {
            return None;
        }
        let menu = menu_here.then(|| {
            div()
                .id(SharedString::from(format!("{key}-menu")))
                .role(Role::ListBox)
                .aria_label("Suggestions")
                .flex()
                .flex_col()
                .p(theme::sz(4.))
                .rounded(theme::sz(10.))
                .border_1()
                .border_color(theme::border_strong())
                .bg(theme::dialog())
                .shadow_md()
                .overflow_hidden()
                .children(self.mchat.menu.iter().enumerate().map(|(n, s)| {
                    let on = self.mchat.menu_at == Some(n);
                    div()
                        .id(SharedString::from(format!("{key}-menu-{n}")))
                        .role(Role::ListBoxOption)
                        .aria_label(format!("{}: {}", s.label, s.detail))
                        .aria_selected(on)
                        .when(on, |d| d.bg(theme::selected()))
                        .flex()
                        .flex_col()
                        .px(theme::sz(10.))
                        .py(theme::sz(5.))
                        .rounded(theme::sz(6.))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::hover()))
                        .child(div().text_size(theme::sz(12.5)).text_color(theme::text()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.label.clone()))
                        .child(div().text_size(theme::sz(11.)).text_color(theme::muted()).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.detail.clone()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.chat_menu_take(n, window, cx)))
                }))
        });
        let chip = attached.map(|attached| {
            div()
                .flex()
                .items_center()
                .gap(theme::sz(6.))
                .text_size(theme::sz(11.5))
                .text_color(theme::text_soft())
                .child(div().flex_none().px(theme::sz(6.)).py(theme::sz(1.)).rounded(theme::sz(5.)).bg(theme::hover()).child(attached.chip()))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(theme::muted()).child(format!("from {}", attached.source)))
                .child(
                    div()
                        .id(SharedString::from(format!("{key}-unattach")))
                        .role(Role::Button)
                        .aria_label(format!("Send without the {}", attached.chip()))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(theme::sz(18.))
                        .rounded(theme::sz(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::hover()))
                        .child(crate::icons::icon(crate::icons::CLOSE, theme::sz(11.), theme::sz(11.), theme::muted()))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mchat.attached = None;
                            cx.notify();
                        })),
                )
        });
        let note = editing.then(|| div().text_size(theme::sz(11.5)).text_color(theme::muted()).child("Editing a queued message: Enter keeps it in its place, Esc leaves it as it was."));
        Some(div().flex().flex_col().flex_none().gap(theme::sz(6.)).children(menu).children(chip).children(note).into_any_element())
    }

    /// The conversation is on screen: what is in it is seen (the count of the bubble and of
    /// Today's tab is of what came after).
    pub(crate) fn chat_seen(&mut self) {
        self.manager.words_new = false;
        let newest = newest_ms(&self.mchat.conversation);
        if self.mchat.seen_ms != Some(newest) && (self.mchat.seen_ms.is_some() || newest > 0) {
            self.mchat.seen_ms = Some(newest);
        }
    }

    /// How many items the panel's thread on Today has to show: the chosen topic's, or all.
    pub(crate) fn chat_items_shown(&self) -> usize {
        match &self.mchat.topic {
            Some(topic) => self.mchat.conversation.topic_items(topic).into_iter().filter(|item| !matches!(item.kind, Kind::Summary { .. } | Kind::Rollover { .. })).count(),
            None => self.mchat.items.len(),
        }
    }

    /// Whether the chat has a failure line to show (its brain cannot think).
    pub(crate) fn chat_fails(&self) -> bool {
        self.mchat.failure.is_some() || matches!(self.mchat.ready, Some(Err(_)))
    }

    /// The chat's failure line (ux-15), if the brain cannot think.
    fn render_chat_failure(&self, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let failure = self.mchat.failure.clone().or_else(|| match &self.mchat.ready {
            Some(Err(_)) => Some(chat::Failure::Health(glasscode_core::runtime::BrainHealth::NotInstalled)),
            _ => None,
        })?;
        let failing = self.mchat.failure_agent.unwrap_or(self.state.manager.brain);
        let view = chat::failure_view(&failure, failing);
        let recovery = view.recovery;
        // The other CLI's account, one click away, when the manager's own agent is out (ux-15).
        let waiting = self.mchat.held.as_ref().is_some_and(|h| !h.held.is_empty()) || self.mchat.unanswered.is_some();
        let other = self.mchat.other_offer.filter(|_| waiting && failing == self.state.manager.brain && chat::other_helps(&failure));
        let other_button = other.map(|other| {
            let account = self.state.default_account(other).map(|a| a.label.clone()).filter(|l| !l.trim().is_empty());
            let aria = match &account {
                Some(label) => format!("{} (its account {label})", chat::other_label(other)),
                None => chat::other_label(other),
            };
            message_button(SharedString::from(format!("{key}-other")), chat::other_label(other), false).role(Role::Button).aria_label(aria).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.chat_ask_other(other, cx)))
        });
        let button = (recovery != chat::Recovery::Wait).then(|| {
            message_button(SharedString::from(format!("{key}-recover")), recovery.label(), false).role(Role::Button).aria_label(recovery.label()).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.chat_recover(recovery, window, cx)))
        });
        Some(
            div()
                .id(SharedString::from(format!("{key}-failure")))
                .role(Role::Alert)
                .aria_label(view.sentence.clone())
                .flex()
                .flex_col()
                .flex_none()
                .gap(theme::sz(4.))
                .px(theme::sz(12.))
                .py(theme::sz(10.))
                .rounded(theme::sz(12.))
                .border_1()
                .border_color(theme::attention())
                .bg(theme::warn_bg())
                .text_size(theme::sz(12.5))
                .line_height(theme::sz(18.))
                .text_color(theme::text())
                .child(view.sentence.clone())
                .child(div().text_size(theme::sz(11.5)).text_color(theme::text_soft()).child(view.still_works))
                .when(button.is_some() || other_button.is_some(), |d| d.child(div().flex().flex_wrap().gap(theme::sz(8.)).pt(theme::sz(4.)).children(button).children(other_button)))
                .into_any_element(),
        )
    }

    /// The failure line's way out.
    fn chat_recover(&mut self, recovery: chat::Recovery, window: &mut Window, cx: &mut Context<Self>) {
        use crate::settings_ui::Section;
        match recovery {
            chat::Recovery::SignIn => self.open_settings(Section::Accounts, window, cx),
            chat::Recovery::Updates => self.open_settings(Section::Updates, window, cx),
            chat::Recovery::ManagerSettings => self.open_settings(Section::Manager, window, cx),
            chat::Recovery::Retry => {
                self.mchat.failure = None;
                if let Some((text, words)) = self.mchat.last_question.clone() {
                    self.manager_ask_as(text, false, words, None, None, cx);
                }
            }
            chat::Recovery::Wait => {}
        }
        cx.notify();
    }

    /// Which other agent the failure line offers: looked for once, when a failure comes (the line
    /// is drawn every frame).
    fn chat_note_other(&mut self) {
        let main = self.state.manager.brain;
        self.mchat.other_offer = match &self.mchat.failure {
            Some(failure) if chat::other_helps(failure) && self.mchat.failure_agent.is_none_or(|a| a == main) && self.chat_other_may_read() => chat::other_agent(main).filter(|other| self.brain_spec_for(Lane::Chat, None, *other).is_some()),
            _ => None,
        };
    }

    /// Whether another account may think for the manager (D17): the gate lets the manager read a
    /// project bound to one account only when that is the manager's (`manager_account`, from
    /// Settings). The other agent's account is not, so with a project bound to the manager's own
    /// account the other agent is not offered: it would read what only that account may.
    fn chat_other_may_read(&self) -> bool {
        let set = self.control_policy_set();
        let Some(mine) = set.manager_account.as_deref() else { return true };
        !self.control.project_keys.values().any(|key| set.policy.of(key).model_account.as_deref() == Some(mine))
    }

    /// The questions held until the limit resets, read the first time they are needed.
    fn chat_held(&mut self) -> &mut chat::HeldFile {
        self.mchat.held.get_or_insert_with(|| chat::HeldFile::load().unwrap_or_default())
    }

    fn chat_keep_held(&self) {
        let Some(kept) = self.mchat.held.clone() else { return };
        std::thread::spawn(move || {
            if let Err(err) = kept.save() {
                log::warn!("manager: the held questions could not be kept ({err})");
            }
        });
    }

    /// Until when questions wait for the limit of the manager's agent and account, if any still do.
    fn chat_holding(&mut self, now_s: i64) -> Option<(i64, bool)> {
        let (agent, account) = (self.state.manager.brain, self.state.manager.account.clone());
        self.chat_held().holding(now_s, agent, account.as_deref())
    }

    /// Hold a question until the limit resets: kept across restarts, said so in the conversation,
    /// and a command that waits for the answer is told where it will come. Every held question
    /// waits for the same reset.
    fn chat_hold_question(&mut self, question: Asked, until: i64, known: bool, on_answer: Option<OnAnswer>, cx: &mut Context<Self>) {
        let now_ms = glasscode_core::clock::now_ms();
        let held = chat::Held { text: question.text.clone(), words: question.words, composed: Some(question.composed), asked_ms: now_ms, until, known, agent: Some(self.state.manager.brain), account: self.state.manager.account.clone(), ..chat::Held::default() };
        self.chat_held().hold(held);
        if self.mchat.unanswered.as_ref().is_some_and(|u| u.text.trim() == question.text.trim()) {
            self.mchat.unanswered = None;
        }
        self.chat_keep_held();
        // The failure line stays (with its way out to the other agent) while questions wait.
        if self.mchat.failure.is_none() {
            self.mchat.failure = Some(chat::Failure::Health(glasscode_core::runtime::BrainHealth::OutOfUsage { until: known.then_some(until) }));
            self.mchat.failure_agent = Some(self.state.manager.brain);
            self.chat_note_other();
        }
        let line = chat::hold_line(until, known, (now_ms / 1000) as i64);
        self.chat_post(Draft { author: Author::App, kind: Kind::Manager { state: Stream::Done }, text: line.clone(), refs: Vec::new(), topic: None });
        if let Some(on_answer) = on_answer {
            on_answer(self, Err(format!("{line} The answer comes in the conversation.")), cx);
        }
    }

    /// A held question whose limit has reset is asked again, one at a time, when the chat is free
    /// (v2's round calls this).
    pub(crate) fn chat_held_tick(&mut self, cx: &mut Context<Self>) {
        if self.mchat.turn.is_some() || !self.mchat.queue.is_empty() {
            return;
        }
        let now_s = (glasscode_core::clock::now_ms() / 1000) as i64;
        let (agent, account) = (self.state.manager.brain, self.state.manager.account.clone());
        let Some(due) = self.chat_held().due(now_s, agent, account.as_deref()).cloned() else { return };
        self.chat_held().take(&due.text);
        self.chat_keep_held();
        self.mchat.failure = None;
        self.chat_post_line(true, format!("The limit reset: answering what you asked at {}, “{}”.", glasscode_core::day::clock((due.asked_ms / 1000) as i64), short_line(&due.text)));
        let composed = due.composed.clone().unwrap_or_else(|| due.text.clone());
        self.chat_send_to(Queued { id: 0, text: due.text, words: due.words }, None, false, None, Some(composed), agent, cx);
        cx.notify();
    }

    /// "Ask Codex instead": the oldest held question (else the one no answer came to) goes to the
    /// other agent's account now, as it was first asked; the manager's own agent stays as it is
    /// (ux-15). Nothing waits: nothing is asked.
    fn chat_ask_other(&mut self, other: AgentKind, cx: &mut Context<Self>) {
        if self.mchat.turn.is_some() {
            return;
        }
        let held = self.chat_held().held.first().cloned();
        let question = match held {
            Some(held) => {
                self.chat_held().take(&held.text);
                self.chat_keep_held();
                let composed = held.composed.unwrap_or_else(|| held.text.clone());
                Asked { text: held.text, words: held.words, composed }
            }
            None => match self.mchat.unanswered.take() {
                Some(question) => question,
                None => return,
            },
        };
        self.chat_post_line(true, format!("Asked {} instead: “{}”.", other.name(), short_line(&question.text)));
        self.chat_send_to(Queued { id: 0, text: question.text, words: question.words }, None, false, None, Some(question.composed), other, cx);
        cx.notify();
    }

    /// An op the manager ran, as a line of the conversation (ux-14): who, what the op said it did,
    /// and Undo while its inverse can be built. Reads, and moves of the window, make none.
    pub(crate) fn chat_action_line(&mut self, op: &glasscode_core::ops::Op, caller: &glasscode_core::caller::Caller, playbook: Option<&str>, reply: &glasscode_core::control::Reply) {
        use glasscode_core::ops::EffectClass;
        let glasscode_core::control::Reply::Done { code, text, data } = reply else { return };
        if *code != glasscode_core::control::code::OK || matches!(op.spec.effect, EffectClass::Read | EffectClass::Navigate) || data.get("moved") == Some(&serde_json::Value::Bool(false)) {
            return;
        }
        let name = self.state.manager.name.clone();
        let (actor, author) = match (caller, playbook) {
            (_, Some(playbook)) => (format!("{name}, under the playbook {playbook}"), Author::Wake(String::new())),
            (glasscode_core::caller::Caller::Manager { lane: Lane::Wake, wake, .. }, None) => (format!("{name} (a wake)"), Author::Wake(wake.clone().unwrap_or_default())),
            _ => (name, Author::Chat),
        };
        let undo = chat::undo_op(op, data);
        let effect: String = glasscode_core::gate::op_hash(op).iter().map(|b| format!("{b:02x}")).collect();
        let what = text.lines().next().unwrap_or(op.spec.summary).trim_end_matches('.').to_string();
        let line = chat::action_line(&actor, &what, undo.is_some());
        if let Some(undo) = undo {
            // What it touched: a later change to any of it ends the Undo (ux-14).
            let targets = glasscode_core::ops::targets(op, &self.world(&crate::control_ui::Caller::you())).unwrap_or_default();
            let keys = chat::undo_keys(op.name(), &serde_json::to_value(op).ok().and_then(|v| v.get("args").cloned()).unwrap_or_default(), &targets);
            self.mchat.undos.insert(effect.clone(), chat::UndoEntry { op: undo, keys, of: glasscode_core::gate::op_hash(op), at_ms: glasscode_core::clock::now_ms() });
        }
        let refs = self.chat_refs(&line);
        self.chat_post(Draft { author, kind: Kind::Action { effect, event: None }, text: line, refs, topic: None });
    }

    /// A later change ends the Undo of an action that touched the same thing (ux-14): every op's
    /// record comes here (`journal_op`).
    pub(crate) fn chat_expire_undos(&mut self, action: &glasscode_core::ops::Action) {
        use glasscode_core::ops::EffectClass;
        if self.mchat.undos.is_empty() || action.code != glasscode_core::control::code::OK || matches!(action.effect, EffectClass::Read | EffectClass::Navigate) {
            return;
        }
        let Ok(op) = glasscode_core::ops::typed(&action.op, action.args.clone()) else { return };
        let (keys, hash) = (chat::undo_keys(&action.op, &action.args, &action.targets), glasscode_core::gate::op_hash(&op));
        self.mchat.undos.retain(|_, entry| !entry.ended_by(&keys, &hash));
    }

    /// The person's word on the nudges of a matter: they are done (closed) in the conversation.
    pub(crate) fn chat_close_nudges(&mut self, matter: &str) {
        let matter = matter.to_string();
        self.chat_write(Box::new(move |conversation| {
            let open: Vec<glasscode_core::conversation::ItemId> = conversation.items().iter().filter(|item| !item.closed && matches!(&item.kind, Kind::Nudge { matter: m } if *m == matter)).map(|item| item.id.clone()).collect();
            for id in open {
                let _ = conversation.close(&id);
            }
        }));
    }

    /// What the manager would have shown, kept as a "Show me" chip for the person (ux-5).
    pub(crate) fn chat_show_me(&mut self, op: &glasscode_core::ops::Op) {
        let text = format!("Show me {}", self.show_me_label(op));
        self.chat_post(Draft { author: Author::App, kind: Kind::Nudge { matter: chat::show_me_matter(op) }, text, refs: Vec::new(), topic: None });
    }

    /// What a "Show me" chip shows: the session by its title, or the place by its name (found in
    /// the journey run: the chip said the op's summary, "show a place in the window: a view, …").
    fn show_me_label(&self, op: &glasscode_core::ops::Op) -> String {
        let named = |word: &str| -> Option<String> {
            let word = word.trim();
            if word.is_empty() {
                return None;
            }
            if let Some(place) = crate::capabilities::Place::parse(word) {
                return Some(chat::show_me_place(&place.name()));
            }
            let id = self.find_session(word, &crate::control_ui::Caller::you()).ok()?;
            self.state.session(&id).map(|s| format!("the session “{}”", self.session_title(s)))
        };
        let label = match op.name() {
            "ui.open" => op.text("place").and_then(named),
            "ui.point" | "manager.show" => op.text("view").and_then(named).or_else(|| op.text("session").and_then(named)),
            _ => None,
        };
        label.unwrap_or_else(|| format!("where it would {}", op.spec.summary))
    }

    /// Stop the answer being written (the chat's Stop, Esc).
    pub(crate) fn chat_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(turn) = &mut self.mchat.turn {
            turn.stopping = true;
            if let Some(stop) = &turn.stop {
                stop.store(true, Ordering::SeqCst);
            }
        }
        cx.notify();
    }

    /// What Enter does in the Today box when the manager is on: it asks the manager, unless the
    /// person chose that it starts a session (`settings.set today.ask false`, or Jump's "Today
    /// box" command). The box's quiet second action does the other.
    pub(crate) fn chat_today_mode(&self) -> StartMode {
        if self.state.prefs.today_ask.0 { StartMode::Ask } else { StartMode::Session }
    }

    /// Whether the chat can answer now, and why not (for the Today box's control): its agent is
    /// looked for when the settings change (`chat_restart`), not each frame.
    pub(crate) fn chat_can_answer(&self) -> Result<(), String> {
        if self.brain_host.is_none() {
            return Err("the manager's brain is not ready yet".into());
        }
        self.mchat.ready.clone().unwrap_or(Ok(()))
    }

    /// What Enter does in the Today box now.
    pub(crate) fn chat_enter(&self) -> chat::Enter {
        chat::enter_meaning(self.state.manager.enabled, self.chat_can_answer(), self.chat_today_mode())
    }
}

/// The chat's thread: it owns the chat lane, and answers one question at a time.
/// `link`: its brain conversation is the store's (the manager's own agent); the other agent's,
/// asked instead, is never linked.
fn chat_thread(inbox: mpsc::Receiver<Job>, events: async_channel::Sender<Event>, host: Arc<crate::brain_host::AppHost>, spec: BrainSpec, hold: glasscode_core::runtime::lanes::Hold, locks: glasscode_core::runtime::lanes::Locks, link: bool) {
    // The events that link a brain conversation into the store; none from an unlinked thread.
    let began = |events: &async_channel::Sender<Event>, event: Event| {
        if link || !matches!(event, Event::Began { .. }) {
            let _ = events.send_blocking(event);
        }
    };
    let mut lane: Option<ChatLane> = None;
    // The brain conversation is linked in the store once its id is known (Codex's only after its
    // first turn); `resumed`: the lane loads one the store named, which may be gone.
    let (mut linked, mut resumed) = (false, false);
    while let Ok(Job::Ask { text, since, next }) = inbox.recv() {
        let host: &dyn Host = host.as_ref();
        let now = glasscode_core::clock::now_ms();
        let before = Ledger::load().unwrap_or_default();
        let mut ledger = before.clone();
        let fresh = |spec: &BrainSpec| {
            let mut spec = spec.clone();
            spec.resume = None;
            ChatLane::new(spec, hold.clone(), locks.clone())
        };
        let lane = lane.get_or_insert_with(|| {
            let mut spec = spec.clone();
            spec.resume = match &next {
                Next::Resume(brain) | Next::RollOver { brain, .. } => Some(brain.clone()),
                Next::First => None,
            };
            resumed = spec.resume.is_some();
            linked = resumed;
            ChatLane::new(spec, hold.clone(), locks.clone())
        });
        if !linked
            && let Some(brain) = lane.brain_id()
        {
            began(&events, Event::Began { brain, agent: spec.agent, rolled: None });
            linked = true;
        }
        // A new day, an idle spell or a long conversation: a summary, then a fresh one.
        if matches!(next, Next::RollOver { .. })
            && let Some(rolled) = lane.roll_over(host, &mut ledger, now)
            && let Some(brain) = rolled.to.clone()
        {
            began(&events, Event::Began { brain, agent: spec.agent, rolled: Some(rolled) });
        }
        let _ = events.send_blocking(Event::Stop(lane.stop_handle()));
        let sender = events.clone();
        let mut on_update = |update: &Update| match update {
            Update::Text(text) => {
                let _ = sender.send_blocking(Event::Text(text.clone()));
            }
            Update::ToolCall { name } => {
                let _ = sender.send_blocking(Event::Tool(name.clone()));
            }
            _ => {}
        };
        let mut result = lane.ask(host, &mut ledger, &text, &since, now, &mut on_update);
        // A conversation the store named that will not load (another account or agent since, or
        // its files gone) fails before its first line: a fresh one starts, linked, and answers.
        // Codex loads it in its first turn, the tool check's (`ALL_TOOLS`), whose failure is the
        // brain's health ("no rollout found for thread id …" in the live checks).
        let gone = match &result {
            Ok((Outcome { end: TurnEnd::Failed(_), checked: false, .. }, _)) => true,
            Err(glasscode_core::runtime::Refusal::Health(glasscode_core::runtime::BrainHealth::Crashed { .. })) => spec.agent == AgentKind::Codex,
            _ => false,
        };
        if resumed && gone {
            lane.brain.stop();
            *lane = fresh(&spec);
            linked = false;
            if let Some(brain) = lane.brain_id() {
                began(&events, Event::Began { brain, agent: spec.agent, rolled: None });
                linked = true;
            }
            let _ = events.send_blocking(Event::Stop(lane.stop_handle()));
            result = lane.ask(host, &mut ledger, &text, &since, now, &mut on_update);
        }
        resumed = false;
        if !linked
            && let Some(brain) = lane.brain_id()
        {
            began(&events, Event::Began { brain, agent: spec.agent, rolled: None });
            linked = true;
        }
        if let Err(err) = glasscode_core::store::update::<Ledger, _>(|stored| stored.add_since(&before, &ledger)) {
            log::warn!("manager: the token ledger could not be kept: {err}");
        }
        let done = match result {
            Ok((outcome, rolled)) => {
                if let Some(rolled) = rolled
                    && let Some(brain) = rolled.to.clone()
                {
                    began(&events, Event::Began { brain, agent: spec.agent, rolled: Some(rolled) });
                }
                Ok(outcome)
            }
            Err(glasscode_core::runtime::Refusal::Health(health)) => {
                let health = with_reset(health, &ledger, now);
                Err((health.sentence(spec.agent), chat::Failure::Health(health)))
            }
            Err(glasscode_core::runtime::Refusal::Budget(blocked)) => Err((blocked.sentence(), chat::Failure::Budget(blocked))),
        };
        if events.send_blocking(Event::Done(done, Some(with_reset(lane.brain.health.clone(), &ledger, now)))).is_err() {
            break;
        }
    }
    if let Some(mut lane) = lane {
        lane.brain.stop();
    }
}

/// A question shortened to one line for the chat's notes about it.
fn short_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line,
    }
}

/// A used-up plan whose CLI did not say until when: the reset of the vendor's windows the ledger
/// read, when one is ahead (the hold's "at 14:20", ux-15).
fn with_reset(health: glasscode_core::runtime::BrainHealth, ledger: &Ledger, now_ms: u64) -> glasscode_core::runtime::BrainHealth {
    use glasscode_core::runtime::BrainHealth;
    match health {
        BrainHealth::OutOfUsage { until: None } => BrainHealth::OutOfUsage { until: chat::reset_from_windows(&ledger.windows, (now_ms / 1000) as i64) },
        other => other,
    }
}

// ----- the chat over the window (ux-3) ---------------------------------------------------------------

/// The newest item's time: what "seen" is measured against.
fn newest_ms(conversation: &Conversation) -> u64 {
    conversation.items().last().map(|item| item.posted.wall_ms).unwrap_or(0)
}

impl Workspace {
    /// Open or close the assistant's panel over the window: the view under it stays (`ui.state`
    /// names it), and its box takes the keys.
    /// `focus`: the person opened it, so its box takes the keys (a brain's `ui.panel chat` does
    /// not take them from wherever the person types). On Today the panel is a tab of the right
    /// panel: opening it shows that tab, and nothing floats.
    pub(crate) fn chat_overlay_set(&mut self, open: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_start(cx);
        self.mchat.seen_ms = Some(newest_ms(&self.mchat.conversation));
        // What it said last is in the chat too.
        (self.manager.words_new, self.manager.words_open) = (false, false);
        if self.view == crate::shell::View::Today {
            self.mchat.overlay = false;
            if open {
                self.assistant_dock(cx);
                if focus && let Some(input) = self.manager.input.clone() {
                    crate::text_input::focus(&input, window, cx);
                }
            }
            return cx.notify();
        }
        let was_focused = self.mchat.overlay_input.as_ref().is_some_and(|input| input.read(cx).focus_handle_clone().is_focused(window));
        self.mchat.overlay = open;
        if open {
            let input = self.chat_overlay_input(cx);
            if focus {
                // What the person had selected can go with their next message, as a chip they
                // see and can take off; never without it.
                if let Some(attached) = self.chat_take_selection(cx) {
                    self.mchat.attached = Some(attached);
                }
                crate::text_input::focus(&input, window, cx);
            }
            self.manager.page.chat_scroll.scroll_to_bottom();
        } else if was_focused {
            // Its box is gone: the keys go back to the window.
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// The chat's own box, made the first time it opens.
    pub(crate) fn chat_overlay_input(&mut self, cx: &mut Context<Self>) -> gpui::Entity<crate::text_input::TextInput> {
        if let Some(input) = &self.mchat.overlay_input {
            return input.clone();
        }
        let name = self.state.manager.name.clone();
        let input = cx.new(|cx| crate::text_input::TextInput::new(format!("Ask {name}"), cx).bare());
        cx.subscribe(&input, |this: &mut Workspace, _, event: &crate::text_input::InputEvent, cx| match event {
            crate::text_input::InputEvent::Submit => this.chat_overlay_send(cx),
            // Esc stops an answer being written, else closes the chat.
            crate::text_input::InputEvent::Cancel if this.mchat.editing.is_some() || !this.mchat.menu.is_empty() => this.chat_box_cancel(cx),
            crate::text_input::InputEvent::Cancel if this.mchat.turn.is_some() => this.chat_stop(cx),
            crate::text_input::InputEvent::Cancel => {
                this.mchat.overlay = false;
                cx.notify();
            }
            crate::text_input::InputEvent::Changed => {
                if let Some(input) = this.mchat.overlay_input.clone() {
                    this.chat_menu_update(&input, cx);
                }
            }
        })
        .detach();
        self.mchat.overlay_input = Some(input.clone());
        input
    }

    pub(crate) fn chat_overlay_send(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.mchat.overlay_input.clone() else { return };
        if self.chat_menu_enter(&input, cx) {
            return;
        }
        let (text, untyped) = {
            let input = input.read(cx);
            let all = input.text();
            let (text, untyped) = glasscode_core::words::trimmed(&all, input.typing());
            (text.to_string(), untyped)
        };
        if text.is_empty() {
            return;
        }
        input.update(cx, |i, cx| i.set_text("", cx));
        if self.chat_save_edit(&text, cx) {
            return;
        }
        // Typed in the manager's chat: the person's words, where they typed them (D1).
        let words = glasscode_core::words::record_with(glasscode_core::words::Origin::Composer(glasscode_core::words::ComposerKind::ManagerChat), &text, &untyped, None, None);
        self.manager_ask_as(text, false, Some(words), None, None, cx);
        cx.notify();
    }

    /// A box's text changed: its "/" or "@" menu (ux-18).
    pub(crate) fn chat_menu_update(&mut self, input: &gpui::Entity<crate::text_input::TextInput>, cx: &mut Context<Self>) {
        let text = input.read(cx).text().to_string();
        let menu = if text.starts_with('/') {
            chat::slash_suggestions(&text)
        } else if chat::at_query(&text).is_some() {
            chat::at_suggestions(&text, &self.chat_nameable())
        } else {
            Vec::new()
        };
        self.mchat.menu_for = (!menu.is_empty()).then(|| input.clone());
        if menu != self.mchat.menu {
            self.mchat.menu_at = None;
        }
        self.mchat.menu = menu;
        cx.notify();
    }

    /// Up or Down in a box whose menu is open: the line before or after, round the ends; the
    /// first Down is the first line, the first Up the last.
    fn chat_menu_move(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.mchat.menu.len();
        if count == 0 {
            return;
        }
        self.mchat.menu_at = Some(match (self.mchat.menu_at, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
        cx.notify();
    }

    /// Enter in a box: the menu line Up and Down are on goes in the box, and nothing is sent yet.
    /// False when the person has not moved in a menu of this box (Enter sends).
    pub(crate) fn chat_menu_enter(&mut self, input: &gpui::Entity<crate::text_input::TextInput>, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.mchat.menu_at.filter(|_| self.mchat.menu_for.as_ref() == Some(input) && !self.mchat.menu.is_empty()) else { return false };
        self.chat_menu_choose(at, cx);
        true
    }

    /// A chat box's keys while its menu is open: Up and Down move in the menu (`ChatMenu`).
    pub(crate) fn chat_menu_keys<E: gpui::InteractiveElement>(&self, element: E, cx: &mut Context<Self>) -> E {
        if self.mchat.menu.is_empty() {
            return element;
        }
        element
            .key_context("ChatMenu")
            .on_action(cx.listener(|this, _: &crate::workspace::ChatMenuUp, _, cx| this.chat_menu_move(false, cx)))
            .on_action(cx.listener(|this, _: &crate::workspace::ChatMenuDown, _, cx| this.chat_menu_move(true, cx)))
    }

    /// What "@" can name: the sessions (newest first), the pull requests the status rounds know,
    /// and the projects.
    fn chat_nameable(&self) -> Vec<chat::Named> {
        let mut sessions: Vec<&glasscode_core::model::Session> = self.state.sessions.iter().collect();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.created_at));
        let mut named: Vec<chat::Named> = sessions.into_iter().map(|s| chat::Named::session(&s.id, &self.session_title(s))).collect();
        let mut prs: Vec<(String, u64, String)> = self.prs.map.values().filter_map(|status| Some((status.repo.clone()?, status.pr.as_ref()?.number, status.pr.as_ref()?.title.clone()))).collect();
        prs.sort();
        prs.dedup();
        named.extend(prs.into_iter().map(|(repo, number, title)| chat::Named::pr(&repo, number, &title)));
        named.extend(self.state.visible_projects().map(|p| chat::Named::project(&p.name)));
        named
    }

    /// A menu line chosen: its text in the box, the box keeps the keys.
    fn chat_menu_take(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.mchat.menu_for.clone() else { return };
        self.chat_menu_choose(n, cx);
        crate::text_input::focus(&input, window, cx);
    }

    /// A menu line's text in its box; the menu closes.
    fn chat_menu_choose(&mut self, n: usize, cx: &mut Context<Self>) {
        let (Some(input), Some(choice)) = (self.mchat.menu_for.clone(), self.mchat.menu.get(n).cloned()) else { return };
        input.update(cx, |i, cx| i.set_text(choice.text.clone(), cx));
        self.mchat.menu.clear();
        self.mchat.menu_at = None;
        cx.notify();
    }

    /// Esc in a box with a menu open or a queued message being edited: that goes, the box stays.
    pub(crate) fn chat_box_cancel(&mut self, cx: &mut Context<Self>) {
        if !self.mchat.menu.is_empty() {
            self.mchat.menu.clear();
            self.mchat.menu_at = None;
        } else if self.mchat.editing.take().is_some() {
            for input in [self.mchat.overlay_input.clone(), self.manager.input.clone()].into_iter().flatten() {
                input.update(cx, |i, cx| i.set_text("", cx));
            }
        }
        cx.notify();
    }

    /// Edit a queued message in the box that is open (the chat over the window, else the page's).
    fn chat_edit_queued(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(queued) = self.mchat.queue.items().find(|q| q.id == id).cloned() else { return };
        let input = match (self.mchat.overlay, self.mchat.overlay_input.clone(), self.manager.input.clone()) {
            (true, Some(input), _) => input,
            (_, _, Some(input)) => input,
            (_, Some(input), _) => input,
            _ => return,
        };
        input.update(cx, |i, cx| i.set_text(queued.text.clone(), cx));
        crate::text_input::focus(&input, window, cx);
        self.mchat.editing = Some(id);
        cx.notify();
    }

    /// The text of a box sent while a queued message was being edited: it takes that message's
    /// place (true), unless it went meanwhile (then it is a new message).
    pub(crate) fn chat_save_edit(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.mchat.editing.take() else { return false };
        let saved = self.mchat.queue.edit(id, text.to_string());
        cx.notify();
        saved
    }

    /// The text selected where the person is (a session's terminal or its Chat view), as an
    /// attachment for the chip: taken only when they open the chat themselves (ux-5).
    fn chat_take_selection(&self, cx: &Context<Self>) -> Option<chat::Attached> {
        if self.view != crate::shell::View::Sessions {
            return None;
        }
        let session = self.active_session()?;
        let title = self.session_title(session);
        // A file being edited in front of the session: what is selected in its editor (U20).
        if let Some(tab) = self.front_file().filter(|tab| tab.editing)
            && let Some(editor) = &tab.editor
        {
            let text = editor.read(cx).doc.selected().to_string();
            return chat::Attached::new(format!("the file {} of “{title}”", tab.path), &text);
        }
        let (source, text) = match self.session_view(session) {
            glasscode_core::model::SessionView::Chat => (format!("the conversation of “{title}”"), self.chat_view_selection(&session.id)?),
            glasscode_core::model::SessionView::Terminal => (format!("the terminal of “{title}”"), self.terminals.get(&session.id)?.read(cx).selected_text()?),
        };
        chat::Attached::new(source, &text)
    }

    /// What the manager said since the chat was last open (its answers, its wakes', Glasscode's),
    /// and the cards that wait for the person: the bubble's count and mark.
    pub(crate) fn chat_unread(&self) -> (usize, usize) {
        let seen = self.mchat.seen_ms.unwrap_or(u64::MAX);
        let unread = self.mchat.items.iter().filter(|item| item.posted.wall_ms > seen && !matches!(item.author, Author::Person) && matches!(item.kind, Kind::Manager { .. } | Kind::Nudge { .. } | Kind::Card { .. } | Kind::Error)).count();
        // What waits for the person is the approvals that are open, not the cards' items.
        (unread, self.control.approvals.len())
    }

    /// A card's pending action still waits for the person.
    fn chat_card_waits(&self, pending: &str) -> bool {
        self.control.approvals.iter().any(|a| a.pending.as_ref().is_some_and(|p| p.id == pending))
    }

    /// The conversation in the panel on Today shows `topic` (None: all of them): `ui.topic`, its
    /// chips.
    pub(crate) fn chat_show_topic(&mut self, topic: Option<glasscode_core::conversation::TopicId>, cx: &mut Context<Self>) {
        self.mchat.topic = topic;
        self.manager.page.earlier = 0;
        self.manager.page.chat_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// The topics of the panel's thread on Today: all of them, or one (M43's topics: a PR's, a
    /// session's, the general one), newest first. None while there is only one.
    pub(crate) fn render_chat_topics(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let topics = self.mchat.topics.clone();
        if topics.len() < 2 && self.mchat.topic.is_none() {
            return None;
        }
        let chosen = self.mchat.topic.clone();
        let chip = |id: SharedString, label: String, on: bool, topic: Option<glasscode_core::conversation::TopicId>, cx: &mut Context<Self>| {
            div()
                .id(id)
                .role(Role::Tab)
                .aria_label(format!("Topic: {label}"))
                .aria_selected(on)
                .flex_none()
                .max_w(theme::sz(160.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .px(theme::sz(8.))
                .py(theme::sz(2.))
                .rounded_full()
                .border_1()
                .text_size(theme::sz(11.5))
                .when(on, |d| d.border_color(theme::text_soft()).text_color(theme::text_strong()).font_weight(FontWeight::MEDIUM))
                .when(!on, |d| d.border_color(theme::button_edge()).text_color(theme::muted()).cursor_pointer().hover(|s| s.text_color(theme::text()).bg(theme::hover())))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let topic = topic.as_ref().map_or_else(|| "all".to_string(), |t| t.as_str().to_string());
                    this.run_op_named("ui.topic", serde_json::json!({ "topic": topic }), window, cx);
                }))
        };
        let mut row: Vec<AnyElement> = vec![chip("chat-topic-all".into(), "All".into(), chosen.is_none(), None, cx).into_any_element()];
        for (n, (id, title)) in topics.into_iter().take(12).enumerate() {
            let on = chosen.as_ref() == Some(&id);
            row.push(chip(SharedString::from(format!("chat-topic-{n}")), title, on, Some(id), cx).into_any_element());
        }
        Some(div().id("chat-topics").role(Role::TabList).aria_label("Topics").flex().flex_none().flex_wrap().gap(theme::sz(5.)).children(row).into_any_element())
    }
}

// ----- the thread, drawn ---------------------------------------------------------------------------

/// What a thread shows: its newest items, and where it is mounted (ids stay unique per mount).
pub struct ThreadView<'a> {
    pub id: &'a str,
    pub limit: usize,
    /// A small surface (the panel over the window, under the Today box): smaller type.
    pub compact: bool,
    /// Long answers start folded, with "Read more" (ux-20): each item is laid out on each frame
    /// the page draws, and Today draws ten times a second.
    pub fold: bool,
    /// It shows the topic chosen in the assistant's panel on Today (the other mounts show all).
    pub topics: bool,
}

/// The fill of the person's own messages: the accent, thin, so the words stay the text colour.
fn you_fill() -> gpui::Hsla {
    let mut fill = theme::accent();
    fill.a = if theme::is_light() { 0.12 } else { 0.2 };
    fill
}

/// A quiet action under a message: a small icon and its word ("Useful", "Undo").
pub(crate) fn quiet_action(id: SharedString, glyph: &'static [u8], label: impl Into<SharedString>) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sz(4.))
        .h(theme::sz(22.))
        .px(theme::sz(6.))
        .rounded(theme::sz(6.))
        .text_size(theme::sz(11.5))
        .text_color(theme::muted())
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
        .child(crate::icons::icon(glyph, theme::sz(12.), theme::sz(12.), theme::muted()))
        .child(label.into())
}

/// A small button in a message: the filled one decides, the other declines.
pub(crate) fn message_button(id: SharedString, label: impl Into<SharedString>, strong: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(theme::sz(26.))
        .px(theme::sz(10.))
        .rounded(theme::sz(7.))
        .text_size(theme::sz(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|d| {
            if strong {
                d.bg(theme::accent()).text_color(theme::on_accent()).hover(|s| s.opacity(0.88))
            } else {
                d.border_1().border_color(theme::button_edge()).text_color(theme::text()).hover(|s| s.bg(theme::hover()))
            }
        })
        .child(label.into())
}

impl Workspace {
    /// The conversation's newest items, the answer being written, and the queued messages: one
    /// component, in the assistant's panel (on Today and over the window) and under the Today
    /// box. A log for screen readers, whose finished messages are its children (ux-16).
    pub(crate) fn render_chat_thread(&self, view: ThreadView, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let topic = self.mchat.topic.as_ref().filter(|_| view.topics);
        let items: Vec<&Item> = match topic {
            Some(topic) => self.mchat.conversation.topic_items(topic).into_iter().filter(|item| !matches!(item.kind, Kind::Summary { .. } | Kind::Rollover { .. })).collect(),
            None => self.mchat.items.iter().collect(),
        };
        let from = items.len().saturating_sub(view.limit);
        let size = if view.compact { 13. } else { 13.5 };
        let name = self.state.manager.name.clone();
        let mut out: Vec<AnyElement> = Vec::new();
        // Why it cannot think, before the person types (ux-15): its sentence, what still works,
        // and one way out.
        if let Some(banner) = self.render_chat_failure(view.id, cx) {
            out.push(banner);
        }
        // Runs of action lines fold into one row each ("3 actions ▸"), opened by the person.
        let shown = &items[from..];
        let actions: Vec<bool> = shown.iter().map(|item| matches!(item.kind, Kind::Action { .. })).collect();
        // The manager's name stands over the first of its messages in a row, not over each.
        let says = |i: usize| matches!(shown[i].kind, Kind::Manager { .. });
        let mut last_said = false;
        for row in chat::rows(&actions) {
            match row {
                chat::Row::One(i) => {
                    out.push(self.render_chat_item(shown[i], &format!("{}-{}", view.id, from + i), size, view.fold, says(i) && !last_said, cx));
                    last_said = says(i);
                }
                chat::Row::Actions(run) => {
                    let first = shown[run.start].id.clone();
                    let open = self.mchat.open_runs.contains(&first);
                    out.push(self.render_chat_run(&shown[run.clone()], first, open, &format!("{}-run-{}", view.id, from + run.start), size, cx));
                    if open {
                        for i in run {
                            out.push(self.render_chat_item(shown[i], &format!("{}-{}", view.id, from + i), size, view.fold, false, cx));
                        }
                    }
                }
            }
        }
        if out.is_empty() && self.mchat.turn.is_none() {
            out.push(div().text_size(theme::sz(12.5)).line_height(theme::sz(18.)).text_color(theme::muted()).child(format!("Ask {name} anything about your sessions, reviews and follow-ups; “what can you do?” lists it all.")).into_any_element());
        }
        if let Some(turn) = &self.mchat.turn {
            out.push(self.render_chat_turn(turn, view.id, size, !last_said, cx));
        }
        for queued in self.mchat.queue.items() {
            let id = queued.id;
            out.push(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .child(
                        div()
                            .id(SharedString::from(format!("{}-queued-{id}", view.id)))
                            .role(Role::ListItem)
                            .aria_label(format!("Queued: {}", queued.text))
                            .flex()
                            .flex_col()
                            .gap(theme::sz(4.))
                            .max_w(relative(0.88))
                            .px(theme::sz(12.))
                            .py(theme::sz(8.))
                            .rounded(theme::sz(14.))
                            .rounded_br(theme::sz(4.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme::border_strong())
                            .text_size(theme::sz(size))
                            .line_height(theme::sz(size * 1.5))
                            .text_color(theme::text_soft())
                            .child(queued.text.clone())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme::sz(2.))
                                    .child(div().flex_1().text_size(theme::sz(11.)).text_color(theme::muted()).child("Queued"))
                                    .child(
                                        quiet_action(SharedString::from(format!("{}-edit-{id}", view.id)), crate::icons::FILE, if self.mchat.editing == Some(id) { "Editing" } else { "Edit" })
                                            .role(Role::Button)
                                            .aria_label("Edit this queued message")
                                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.chat_edit_queued(id, window, cx))),
                                    )
                                    .child(
                                        quiet_action(SharedString::from(format!("{}-unqueue-{id}", view.id)), crate::icons::CLOSE, "Remove")
                                            .role(Role::Button)
                                            .aria_label("Remove this queued message")
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.mchat.queue.remove(id);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        div().id(SharedString::from(format!("{}-log", view.id))).role(Role::Log).aria_label(format!("Conversation with {name}")).flex().flex_col().gap(theme::sz(14.)).children(out)
    }

    /// Over the manager's box while requests wait for an OK, however long ago it said that nothing
    /// needs you: how many, and the way to them.
    pub(crate) fn chat_requests_line(&self, docked: bool, cx: &mut Context<Self>) -> Option<Div> {
        let words = crate::today_cards::requests_wait(self.control.approvals.len())?;
        let id = if docked { "manager-requests" } else { "chat-overlay-requests" };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sz(8.))
                .pl(theme::sz(16.))
                .pr(theme::sz(10.))
                .pt(theme::sz(8.))
                .text_size(theme::sz(12.5))
                .text_color(theme::text_soft())
                .child(crate::ui::dot(theme::attention()))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(words))
                .child(crate::ui::word_link(id, "Open Inbox").role(Role::Link).aria_label("Open Inbox, where the requests are").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_inbox(window, cx)))),
        )
    }

    /// The manager's orb and name over what it says.
    fn chat_name_line(&self) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(6.))
            .text_size(theme::sz(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::text_soft())
            .child(self.manager_orb("manager-thread-orb", 18., false, crate::manager_ui::mark(18., false)))
            .child(self.state.manager.name.clone())
    }

    /// A run of action lines as one row: how many, and the newest while it is closed; a click
    /// opens or closes it.
    fn render_chat_run(&self, run: &[&Item], first: glasscode_core::conversation::ItemId, open: bool, key: &str, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let newest = run.last().map(|item| item.text.clone()).unwrap_or_default();
        let label = chat::run_label(run.len(), open);
        div()
            .id(SharedString::from(key.to_string()))
            .role(Role::Button)
            .aria_label(if open { format!("{} actions: close them", run.len()) } else { format!("{} actions, the newest: {newest}. Open them", run.len()) })
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sz(8.))
            .h(theme::sz(26.))
            .px(theme::sz(8.))
            .rounded(theme::sz(8.))
            .bg(theme::hover())
            .text_size(theme::sz(size - 1.5))
            .text_color(theme::muted())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::text()))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(theme::text_soft()).child(label))
            .when(!open, |d| d.child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(newest)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.chat_toggle_run(&first, cx)))
            .into_any_element()
    }

    /// Open or close a run of action lines.
    fn chat_toggle_run(&mut self, first: &glasscode_core::conversation::ItemId, cx: &mut Context<Self>) {
        if !self.mchat.open_runs.remove(first) {
            self.mchat.open_runs.insert(first.clone());
        }
        cx.notify();
    }

    /// One item of the conversation. `named`: the manager's name stands over it.
    fn render_chat_item(&self, item: &Item, key: &str, size: f32, fold: bool, named: bool, cx: &mut Context<Self>) -> AnyElement {
        let words = || div().text_size(theme::sz(size)).line_height(theme::sz(size * 1.5));
        // A note in the thread: what waits, what was decided, an error. As wide as the thread.
        let note = || words().flex().flex_col().flex_none().gap(theme::sz(8.)).px(theme::sz(12.)).py(theme::sz(10.)).rounded(theme::sz(12.));
        let small = |text: &'static str, color: gpui::Hsla| div().text_size(theme::sz(11.)).font_weight(FontWeight::MEDIUM).text_color(color).child(text);
        match &item.kind {
            Kind::You { .. } | Kind::V1 { who: glasscode_core::manager::Who::You } => div()
                .flex()
                .flex_none()
                .justify_end()
                .child(words().max_w(relative(0.88)).px(theme::sz(12.)).py(theme::sz(8.)).rounded(theme::sz(14.)).rounded_br(theme::sz(4.)).bg(you_fill()).text_color(theme::text_strong()).child(item.text.clone()))
                .into_any_element(),
            Kind::Manager { state } => {
                let mut sel = crate::chat_select::Selection::default();
                // A long answer in a small surface: its start, and "Read more" (ux-20).
                let clipped = fold.then(|| chat::clip_long(&item.text, chat::READ_MORE_AT)).flatten();
                let open = self.mchat.expanded.contains(&item.id);
                let shown = match (&clipped, open) {
                    (Some(start), false) => start.clone(),
                    _ => item.text.clone(),
                };
                let reply = crate::chat_ui::render_reply_at(&shown, key, &mut sel, cx.entity().downgrade(), size * theme::scale());
                let more = clipped.map(|_| {
                    let id = item.id.clone();
                    div().flex().ml(theme::sz(-6.)).child(
                        quiet_action(SharedString::from(format!("{key}-more")), crate::icons::CHEVRON_DOWN, if open { "Show less" } else { "Read more" })
                            .role(Role::Button)
                            .aria_label(if open { "Show less" } else { "Read more" })
                            .aria_expanded(open)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if !this.mchat.expanded.remove(&id) {
                                    this.mchat.expanded.insert(id.clone());
                                }
                                cx.notify();
                            })),
                    )
                });
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .min_w_0()
                    .gap(theme::sz(6.))
                    .when(named, |d| d.child(self.chat_name_line()))
                    .child(words().min_w_0().text_color(theme::text()).child(reply))
                    .children(more)
                    .when(*state == Stream::Stopped, |d| d.child(small("Stopped", theme::muted())))
                    .children(self.render_chips(&item.text, key, cx))
                    .into_any_element()
            }
            Kind::Error => note().bg(theme::error_bg()).text_color(theme::error_text()).text_size(theme::sz(size - 1.)).child(item.text.clone()).into_any_element(),
            // An approval card, inline (M21.2): Approve and Deny while it waits (ux-14, M52.2).
            Kind::Card { pending } if self.chat_card_waits(pending) => {
                let number = self.control.approvals.iter().find(|a| a.pending.as_ref().is_some_and(|p| &p.id == pending)).map(|a| a.id).unwrap_or_default();
                let decide = |answer: &'static str, label: &'static str, cx: &mut Context<Self>| {
                    message_button(SharedString::from(format!("{key}-{answer}")), label, answer == "allow")
                        .role(Role::Button)
                        .aria_label(format!("{label}: {}", item.text))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.run_op_named("approvals.decide", serde_json::json!({ "id": number.to_string(), "answer": answer }), window, cx)))
                };
                note()
                    .border_1()
                    .border_color(theme::attention())
                    .bg(theme::raised())
                    .text_color(theme::text())
                    .child(div().flex().items_center().gap(theme::sz(6.)).child(crate::ui::dot(theme::attention())).child(small("Waiting for you", theme::text_soft())))
                    .child(item.text.clone())
                    .child(div().flex().gap(theme::sz(8.)).child(decide("allow", "Approve", cx)).child(decide("deny", "Deny", cx)))
                    .into_any_element()
            }
            Kind::Card { .. } => note().border_1().border_color(theme::border()).text_color(theme::text_soft()).child(small("Decided", theme::muted())).child(item.text.clone()).into_any_element(),
            // What the manager would have shown: the person's to take (ux-5).
            Kind::Nudge { matter } if matter.starts_with(chat::SHOW_ME) && !item.closed => {
                let (matter, id) = (matter.clone(), item.id.clone());
                note()
                    .bg(theme::hover())
                    .text_color(theme::text_soft())
                    .child(item.text.clone())
                    .child(
                        div().flex().child(
                            message_button(SharedString::from(format!("{key}-show")), "Show me", false).role(Role::Button).aria_label(item.text.clone()).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if let Some(op) = chat::show_me_op(&matter) {
                                    this.run_op_named(op.name(), serde_json::to_value(&op).ok().and_then(|v| v.get("args").cloned()).unwrap_or_default(), window, cx);
                                }
                                let id = id.clone();
                                this.chat_write(Box::new(move |conversation| {
                                    let _ = conversation.close(&id);
                                }));
                            })),
                        ),
                    )
                    .into_any_element()
            }
            // The person's word on a nudge (ux-22): counted for its family, as a threshold.
            Kind::Nudge { matter } if !item.closed => {
                let project = item.refs.iter().find_map(|r| match r {
                    glasscode_core::conversation::Ref::Project(key) => Some(key.as_str().to_string()),
                    _ => None,
                });
                let say = |answer: &'static str, glyph: &'static [u8], label: &'static str, cx: &mut Context<Self>| {
                    let (matter, project) = (matter.clone(), project.clone());
                    quiet_action(SharedString::from(format!("{key}-{answer}")), glyph, label).role(Role::Button).aria_label(format!("{label}: {}", item.text)).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let mut args = serde_json::json!({ "matter": matter, "answer": answer });
                        if let Some(project) = &project {
                            args["project"] = serde_json::json!(project);
                        }
                        this.run_op_named("manager.feedback", args, window, cx);
                    }))
                };
                note()
                    .gap(theme::sz(4.))
                    .bg(theme::hover())
                    .text_color(theme::text())
                    .child(item.text.clone())
                    // The links start where the words do: their own padding is taken back.
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x(theme::sz(4.))
                            .ml(theme::sz(-6.))
                            .child(say("useful", crate::icons::THUMB_UP, "Useful", cx))
                            .child(say("not-useful", crate::icons::THUMB_DOWN, "Not useful", cx))
                            .child(say("fewer", crate::icons::MOON, "Fewer like this", cx)),
                    )
                    .into_any_element()
            }
            Kind::Nudge { .. } => note().bg(theme::hover()).text_color(theme::muted()).child(item.text.clone()).into_any_element(),
            // What the manager did, with Undo while its inverse holds (ux-14).
            Kind::Action { effect, .. } => {
                let undo = self.mchat.undos.get(effect).filter(|entry| entry.holds(glasscode_core::clock::now_ms())).map(|entry| entry.op.clone());
                let effect = effect.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap(theme::sz(8.))
                    .text_size(theme::sz(size - 1.5))
                    .line_height(theme::sz((size - 1.5) * 1.5))
                    .text_color(theme::muted())
                    .child(div().flex_none().pt(theme::sz(3.)).child(crate::icons::icon(crate::icons::CHECK, theme::sz(12.), theme::sz(12.), theme::muted())))
                    .child(div().flex_1().min_w_0().child(item.text.clone()))
                    .when_some(undo, |d, undo| {
                        d.child(quiet_action(SharedString::from(format!("{key}-undo")), crate::icons::BACK, "Undo").role(Role::Button).aria_label(format!("Undo: {}", item.text)).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.mchat.undos.remove(&effect);
                            let args = serde_json::to_value(&undo).ok().and_then(|v| v.get("args").cloned()).unwrap_or_default();
                            this.run_op_named(undo.name(), args, window, cx);
                        })))
                    })
                    .into_any_element()
            }
            // Glasscode's own line: who asked, what changed.
            _ => div().flex_none().text_size(theme::sz(size - 1.5)).line_height(theme::sz((size - 1.5) * 1.5)).text_color(theme::muted()).child(item.text.clone()).into_any_element(),
        }
    }

    /// The answer being written: its text so far, what it is doing, and Stop.
    fn render_chat_turn(&self, turn: &Turn, key: &str, size: f32, named: bool, cx: &mut Context<Self>) -> AnyElement {
        let name = self.state.manager.name.clone();
        let mut sel = crate::chat_select::Selection::default();
        let waits = turn.text.trim().is_empty();
        let body: AnyElement = if waits {
            // It waits for the first words. A still mark: a turn can last minutes, and a spinner
            // would draw the whole window for all of it (the header's dot says "thinking" too).
            div()
                .flex()
                .items_center()
                .gap(theme::sz(8.))
                .text_color(theme::muted())
                .child(crate::ui::dot(theme::link()))
                .child(if turn.stopping { "Stopping…".to_string() } else { turn.activity.clone().unwrap_or_else(|| "Thinking…".to_string()) })
                .into_any_element()
        } else {
            crate::chat_ui::render_reply_at(&turn.text, &format!("{key}-turn"), &mut sel, cx.entity().downgrade(), size * theme::scale())
        };
        let waiting_whole = !turn.caps.streams_text && turn.text.is_empty();
        div()
            .id(SharedString::from(format!("{key}-turn")))
            // Not a live region: the log announces the answer once, when it is posted, not each
            // part as it streams (ux-16).
            .role(Role::Group)
            .aria_label(format!("{name} is answering"))
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(theme::sz(6.))
            .text_size(theme::sz(size))
            .line_height(theme::sz(size * 1.5))
            .text_color(theme::text())
            .when(named, |d| d.child(self.chat_name_line()))
            .child(body)
            .when_some(turn.activity.clone().filter(|_| !waits), |d, activity| d.child(div().text_size(theme::sz(11.5)).text_color(theme::muted()).child(activity)))
            .when(waiting_whole, |d| d.child(div().text_size(theme::sz(11.5)).text_color(theme::muted()).child("Its answer comes all at once when it is done.")))
            .child(
                div().flex().ml(theme::sz(-6.)).child(
                    quiet_action(SharedString::from(format!("{key}-stop")), crate::icons::STOP, turn.caps.stop_words()).role(Role::Button).aria_label("Stop the answer").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.chat_stop(cx))),
                ),
            )
            .into_any_element()
    }

    /// The references of a message as chips that open their place (ux-20); none: nothing.
    fn render_chips(&self, text: &str, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (sessions, repos) = self.chat_known();
        let chips = chat::chips_from_references(text, &sessions, &repos);
        if chips.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::sz(6.))
                .children(chips.into_iter().enumerate().map(|(n, chip)| {
                    let target = chip.target.clone();
                    let glyph = match &chip.target {
                        ChipTarget::Session(_) => crate::icons::SESSIONS,
                        ChipTarget::Pr { .. } => crate::icons::PULL_REQUEST,
                    };
                    let label = chip.label.clone();
                    div()
                        .id(SharedString::from(format!("{key}-chip-{n}")))
                        .role(Role::Link)
                        .aria_label(format!("Open {label}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(theme::sz(5.))
                        .max_w_full()
                        .h(theme::sz(24.))
                        .px(theme::sz(8.))
                        .rounded(theme::sz(7.))
                        .border_1()
                        .border_color(theme::button_edge())
                        .text_size(theme::sz(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_soft())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                        .child(crate::icons::icon(glyph, theme::sz(12.), theme::sz(12.), theme::muted()))
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.chat_open(&target, window, cx)))
                }))
                .into_any_element(),
        )
    }

    /// A chip's place: the session, or the session on the pull request, else the PR on the forge.
    fn chat_open(&mut self, target: &ChipTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            ChipTarget::Session(id) => self.open_session(id, window, cx),
            ChipTarget::Pr { repo, number } => {
                let session = self.prs.map.iter().find(|(_, s)| s.repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(repo)) && s.pr.as_ref().is_some_and(|p| p.number == *number)).map(|(id, _)| id.clone());
                match session {
                    Some(id) => self.open_session(&id, window, cx),
                    None => crate::center::open_url(&format!("https://github.com/{repo}/pull/{number}"), cx),
                }
            }
        }
    }
}

// ----- a made-up conversation, for screen checks ---------------------------------------------------

impl Workspace {
    /// Debug builds, a screen check (`GLASSCODE_DEBUG_TODAY=chat` or `thinking`): a made-up
    /// conversation with the manager, kept in the conversation store of a scratch Glasscode
    /// folder (never the person's own: `GLASSCODE_HOME` must name one) when that store is empty,
    /// and a made-up answer to each message sent after it. `thinking`: an answer that is being
    /// written, and stays so. No name, repository or number here is a real one.
    pub(crate) fn chat_debug_sample(&mut self, thinking: bool, long: bool, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions) || !self.state.manager.enabled || std::env::var("GLASSCODE_HOME").map_or(true, |home| home.is_empty()) {
            return;
        }
        self.chat_start(cx);
        self.mchat.debug_sample = true;
        let name = self.state.manager.name.clone();
        let you = |text: &str| Draft { author: Author::Person, kind: Kind::You { words: glasscode_core::words::record(glasscode_core::words::Origin::Pasted, text, None, None), reply_to: None }, text: text.to_string(), refs: Vec::new(), topic: None };
        let says = |text: &str| Draft { author: Author::Chat, kind: Kind::Manager { state: Stream::Done }, text: text.to_string(), refs: Vec::new(), topic: None };
        let did = |n: u8, text: &str| Draft { author: Author::Chat, kind: Kind::Action { effect: format!("{n:02x}").repeat(32), event: None }, text: text.to_string(), refs: Vec::new(), topic: None };
        let drafts = vec![
            you("What needs me today?"),
            says("Three things, most pressing first:

- **Port the settings page** (acme/app#48): two checks fail on the same test. The session is asked to fix it.
- **Speed up the build cache** stopped on a question: keep the old cache key for one release, or drop it now?
- Sam Example asked for your review of `acme/tools#31`.

Nothing else waits. Two sessions are moving without you."),
            did(1, &format!("{name} asked “Port the settings page” to fix the failing checks")),
            did(2, &format!("{name} moved “Write the release notes” to Waiting on others")),
            did(3, &format!("{name} kept a follow-up on acme/tools#31 for Sam Example")),
            Draft { author: Author::Wake("sample".into()), kind: Kind::Nudge { matter: "sample:flaky-test".into() }, text: "The import test failed twice this week on Windows and passed on a second run both times. It may be flaky rather than broken.".into(), refs: Vec::new(), topic: None },
            you("Keep the old cache key for one release. And start a session on the flaky import test."),
            says("Done: I told the session to keep the old key for one release, and it went on.

For the import test I would start in a new worktree of `acme/app`, with the two failed runs as its first message. Say “go” and I start it."),
            Draft { author: Author::App, kind: Kind::Card { pending: "sample-decided".into() }, text: format!("{name} asked to send “The fix is pushed, please look again” to Sam Example."), refs: Vec::new(), topic: None },
        ];
        // `long`: the same exchange many times over, to see a long thread and its earlier part.
        let mut drafts = drafts;
        if long {
            let more: Vec<Draft> = (0..12).flat_map(|n| [you(&format!("And what about check {n}?")), says(&format!("Check {n} is green on `acme/app`. Nothing else changed since you last asked.\n\n- It ran {n} minutes\n- No test was skipped"))]).collect();
            drafts.extend(more);
        }
        self.chat_write(Box::new(move |conversation| {
            if !conversation.items().is_empty() {
                return;
            }
            for draft in drafts {
                if let Err(err) = conversation.post(draft) {
                    log::warn!("the made-up conversation could not be kept: {err}");
                }
            }
        }));
        if thinking {
            let agent = self.state.manager.brain;
            let question = Asked { text: String::new(), words: None, composed: String::new() };
            self.manager.thinking = true;
            self.mchat.turn = Some(Turn { text: String::new(), activity: Some("Reading the checks of acme/app#48…".into()), caps: Caps::of(agent), stop: None, stopping: false, on_answer: None, voice: false, for_person: true, sent: std::time::Instant::now(), first_text_ms: None, agent, question });
        }
        cx.notify();
    }

    /// The made-up answer of a screen check: it thinks for a moment, then says so.
    fn chat_debug_answer(&mut self, question: Asked, agent: AgentKind, caps: Caps, cx: &mut Context<Self>) {
        let asked = short_line(&question.text);
        self.manager.thinking = true;
        self.mchat.turn = Some(Turn { text: String::new(), activity: None, caps, stop: None, stopping: false, on_answer: None, voice: false, for_person: true, sent: std::time::Instant::now(), first_text_ms: None, agent, question });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |ws, cx| {
                let stopped = ws.mchat.turn.as_ref().is_some_and(|turn| turn.stopping);
                let end = if stopped { TurnEnd::Stopped } else { TurnEnd::Answered(format!("This is a screen check, so no agent thinks here. You asked: “{asked}”.

In the app I would answer from your sessions, reviews and follow-ups.")) };
                ws.chat_done(Ok(Outcome { end, usage: Default::default(), health: None, checked: true, tools_called: Vec::new() }), None, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

// ----- asking it (the voice, the Try phrases, `manager ask`) ----------------------------------------

impl Workspace {
    /// The person said or typed something to it: the chat lane answers (M52.1).
    pub fn manager_ask(&mut self, text: String, voice: bool, cx: &mut Context<Self>) {
        self.mtick_ask(text, voice, None, cx);
    }

    /// A question with whose words it is (M52.1, the v2 chat): `words`, the person's record from
    /// the box they typed in; `asker`, who asked when it was not the person (a command), and
    /// `on_answer` called with what it says (or why it could not answer): `glasscode manager ask`
    /// waits for it.
    pub fn manager_ask_as(&mut self, text: String, voice: bool, words: Option<glasscode_core::words::WordsId>, asker: Option<String>, on_answer: Option<OnAnswer>, cx: &mut Context<Self>) {
        if self.state.manager.enabled && !text.trim().is_empty() {
            return self.chat_ask(text.trim().to_string(), words, asker, voice, on_answer, cx);
        }
        self.mtick_ask(text, voice, on_answer, cx);
    }

    /// A question to the chat. Said, or put in the box by the app (a Try phrase): its words are
    /// recorded as such (D1). One that cannot be asked is answered with why.
    fn mtick_ask(&mut self, text: String, voice: bool, on_answer: Option<OnAnswer>, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if self.state.manager.enabled && !text.is_empty() {
            let origin = if voice { glasscode_core::words::Origin::Voice } else { glasscode_core::words::Origin::Pasted };
            let words = glasscode_core::words::record(origin, &text, None, None);
            return self.chat_ask(text, Some(words), None, voice, on_answer, cx);
        }
        let why = if !self.state.manager.enabled {
            "The manager is switched off. Settings › Manager switches it on."
        } else if text.is_empty() {
            "There was nothing to answer."
        } else {
            // Only a home whose engine switch could not be written is still at v1 (M56).
            "The manager runs with Manager v2 only. Settings › Manager switches to it."
        };
        if let Some(on_answer) = on_answer {
            on_answer(self, Err(why.to_string()), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    /// M56.2: the chat's answers from code are v2's own (`runtime::quick`), on the work ledger's
    /// follow-ups and memstore: nothing at v2 asks v1's harness for an answer.
    #[test]
    fn no_answer_comes_from_the_harness() {
        let source = include_str!("manager_chat.rs");
        let code = &source[..source.find("#[cfg(test)]\nmod tests").unwrap()];
        assert!(!code.contains(".quick_answer("), "v1's quick_answer");
        assert!(code.contains("glasscode_core::runtime::quick::asked("));
    }
}
