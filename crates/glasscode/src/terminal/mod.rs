//! Glasscode's terminal: `alacritty_terminal` for emulation, GPUI for drawing and input.

pub(crate) mod colors;
pub mod files;
mod keys;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use alacritty_terminal::event::{Event as AlacEvent, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use gpui::{
    App, AppContext, BorderStyle, Bounds, ClipboardItem, Context, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollWheelEvent, ShapedLine, SharedString,
    StrikethroughStyle, Styled, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    actions, canvas, div, fill, font, outline, point, px, size,
};


actions!(terminal, [Copy, Paste, ClearScrollback]);

const LINE_HEIGHT_RATIO: f32 = 1.38;

#[derive(Clone)]
struct EventProxy(async_channel::Sender<AlacEvent>);

impl EventListener for EventProxy {
    fn send_event(&self, event: AlacEvent) {
        let _ = self.0.try_send(event);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct GridSize {
    cols: usize,
    lines: usize,
    cell_width: Pixels,
    line_height: Pixels,
}

impl GridSize {
    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.cols as u16,
            cell_width: f32::from(self.cell_width) as u16,
            cell_height: f32::from(self.line_height) as u16,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// What to run inside a terminal.
#[derive(Clone, Debug)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: HashMap<String, String>,
}

pub enum TerminalEvent {
    Exited(Option<i32>),
    TitleChanged,
    Bell,
    /// Something to tell the person (a pasted file could not be sent).
    Notice(String),
}

pub struct TerminalView {
    term: Arc<FairMutex<Term<EventProxy>>>,
    notifier: Notifier,
    focus: FocusHandle,
    size: GridSize,
    origin: Point<Pixels>,
    scroll_remainder: Pixels,
    selecting: bool,
    pub title: String,
    pub exit_code: Option<Option<i32>>,
    /// When the person last typed or pasted here, and when the program last drew: messages
    /// Glasscode types in by itself wait for both to be quiet.
    pub last_typed: Option<std::time::Instant>,
    pub last_output: std::time::Instant,
    /// Where pasted and dropped files go so the program can read them.
    pub files: files::FileTarget,
    /// Text Windows types as characters, and an IME's text not typed yet (see the input handler).
    typed: keys::TypedText,
    /// The process of the program the terminal started (`child_pid`).
    child_pid: Option<u32>,
    /// The session whose keys the person types here, for the words ledger and the shell-tab
    /// caller ([`TerminalView::watch_input`]).
    input: Option<Watch>,
    _events: Task<()>,
}

/// What the person types into a session's terminal: an agent's line goes to the words ledger
/// on Enter; in a shell only the time of an Enter on a `glasscode` line is kept (people type
/// passwords there), so the app knows that command was the person's (design D2).
struct Watch {
    session: String,
    shell: bool,
    line: glasscode_core::words::InputLine,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

struct Prepared {
    term: Arc<FairMutex<Term<EventProxy>>>,
    notifier: Notifier,
    rx: async_channel::Receiver<AlacEvent>,
    size: GridSize,
    child_pid: Option<u32>,
}

fn prepare(spec: SpawnSpec) -> anyhow::Result<Prepared> {
    // alacritty writes the program into the command line without quotation marks and lets Windows
    // find it there. Windows then tries each piece up to a space as a program first: for
    // `C:\Program Files\nodejs\node.exe` a file `C:\Program.exe` would start in its place. A
    // Windows path has no `"` of its own.
    #[cfg(windows)]
    let spec = if spec.program.contains([' ', '\t']) && !spec.program.starts_with('"') {
        SpawnSpec {
            program: format!("\"{}\"", spec.program),
            ..spec
        }
    } else {
        spec
    };
    // In chat view the terminal is never painted, so it keeps this size (prepaint only
    // resizes it once it is shown). Give it enough rows that a full-screen prompt — Codex's
    // folder-trust selector, onboarding — isn't clipped above the region chat reads back.
    let size = GridSize {
        cols: 100,
        lines: 48,
        cell_width: px(8.),
        line_height: px(18.),
    };
    let (tx, rx) = async_channel::unbounded();
    let proxy = EventProxy(tx);
    let config = Config {
        scrolling_history: 20_000,
        ..Config::default()
    };
    let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));

    let mut env = spec.env;
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("COLORTERM".into(), "truecolor".into());
    env.insert("TERM_PROGRAM".into(), "Glasscode".into());
    let options = tty::Options {
        shell: Some(tty::Shell::new(spec.program, spec.args)),
        working_directory: Some(spec.cwd),
        drain_on_exit: true,
        env,
        // An argument with a space must reach the program as one argument.
        #[cfg(windows)]
        escape_args: true,
    };
    let pty = tty::new(&options, size.window_size(), 0)?;
    // The shell or agent itself (the event loop takes the PTY next): the root of the session's
    // processes for the resource list.
    #[cfg(windows)]
    let child_pid = pty.child_watcher().pid().map(|pid| pid.get());
    #[cfg(unix)]
    let child_pid = Some(pty.child().id());
    let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
    let notifier = Notifier(event_loop.channel());
    event_loop.spawn();
    Ok(Prepared {
        term,
        notifier,
        rx,
        size,
        child_pid,
    })
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        // Stops the I/O thread; dropping the PTY hangs up the child process.
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}

impl TerminalView {
    /// Start `spec` in a new terminal.
    pub fn spawn(spec: SpawnSpec, cx: &mut App) -> anyhow::Result<gpui::Entity<Self>> {
        let prepared = prepare(spec)?;
        Ok(cx.new(|cx| Self::from_prepared(prepared, cx)))
    }

    fn from_prepared(prepared: Prepared, cx: &mut Context<Self>) -> Self {
        let Prepared {
            term,
            notifier,
            rx,
            size,
            child_pid,
        } = prepared;
        let events = cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let mut batch = vec![event];
                while let Ok(event) = rx.try_recv() {
                    batch.push(event);
                }
                let alive = this.update(cx, |this, cx| {
                    for event in batch {
                        this.handle_event(event, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            term,
            notifier,
            focus: cx.focus_handle(),
            size,
            origin: Point::default(),
            scroll_remainder: px(0.),
            selecting: false,
            title: String::new(),
            exit_code: None,
            last_typed: None,
            last_output: std::time::Instant::now(),
            files: files::FileTarget::Local,
            typed: keys::TypedText::default(),
            child_pid,
            input: None,
            _events: events,
        }
    }

    /// From now on, the person's keys here are `session`'s (a shell's, or an agent's). Only the
    /// key and paste events of this view count; what Glasscode writes in ([`TerminalView::write`],
    /// [`TerminalView::paste_text`]) never does.
    pub fn watch_input(&mut self, session: String, shell: bool) {
        self.input = Some(Watch { session, shell, line: Default::default() });
    }

    /// A key the person pressed, as the bytes it sends to the program.
    fn person_key(&mut self, bytes: &[u8]) {
        let Some(shell) = self.input.as_ref().map(|watch| watch.shell) else { return };
        if shell {
            if bytes == b"\r" && glasscode_core::caller::runs_glasscode(&self.cursor_line()) {
                if let Some(watch) = &self.input {
                    glasscode_core::caller::note_typed_command(&watch.session);
                }
            }
            return;
        }
        let Some(watch) = &mut self.input else { return };
        if let Some((text, untyped)) = watch.line.key(bytes) {
            glasscode_core::words::record_with(glasscode_core::words::Origin::TerminalKeys, &text, &untyped, Some(&watch.session), None);
        }
    }

    /// Text the person pasted or dropped here, or an input method typed.
    fn person_text(&mut self, text: &str, pasted: bool) {
        if let Some(watch) = self.input.as_mut().filter(|watch| !watch.shell) {
            if pasted {
                watch.line.paste(text);
            } else {
                watch.line.typed(text);
            }
        }
    }

    /// The line the cursor is on, with the rows the terminal wrapped into it (what a shell shows
    /// of the command being typed, after its prompt). It is only looked at, never kept.
    fn cursor_line(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let cursor = grid.cursor.point.line;
        let cols = grid.columns();
        let row_text = |line: Line| -> String { (0..cols).map(|col| grid[line][Column(col)].c).collect() };
        let wrapped = |line: Line| cols > 0 && grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let mut first = cursor;
        while first > grid.topmost_line() && cursor.0 - first.0 < 4 && wrapped(Line(first.0 - 1)) {
            first = Line(first.0 - 1);
        }
        (first.0..=cursor.0).map(|line| row_text(Line(line))).collect()
    }

    /// The process of the program the terminal started (the shell or the agent, not what it
    /// started in turn); None when it has ended or the system did not say.
    // The resources of the status bar (slice U17) read it.
    pub fn child_pid(&self) -> Option<u32> {
        if self.exit_code.is_some() {
            return None;
        }
        self.child_pid
    }

    fn handle_event(&mut self, event: AlacEvent, cx: &mut Context<Self>) {
        match event {
            AlacEvent::Wakeup => {
                self.last_output = std::time::Instant::now();
                cx.notify()
            }
            AlacEvent::Title(title) => {
                self.title = title;
                cx.emit(TerminalEvent::TitleChanged);
            }
            AlacEvent::ResetTitle => {
                self.title.clear();
                cx.emit(TerminalEvent::TitleChanged);
            }
            AlacEvent::Bell => cx.emit(TerminalEvent::Bell),
            AlacEvent::PtyWrite(text) => self.notifier.notify(text.into_bytes()),
            AlacEvent::ClipboardStore(_, text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            AlacEvent::ClipboardLoad(_, format) => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                self.notifier.notify(format(&text).into_bytes());
            }
            AlacEvent::ColorRequest(index, format) => {
                // Programs ask for the palette (0-255) and for the default foreground (256),
                // background (257) and cursor (258) colors to pick a light or dark theme.
                let term = self.term.lock();
                let color = colors::for_request(index, term.colors());
                drop(term);
                self.notifier.notify(format(color).into_bytes());
            }
            AlacEvent::TextAreaSizeRequest(format) => {
                self.notifier
                    .notify(format(self.size.window_size()).into_bytes());
            }
            AlacEvent::ChildExit(status) => {
                self.exit_code = Some(status.code());
                cx.emit(TerminalEvent::Exited(status.code()));
                cx.notify();
            }
            AlacEvent::Exit => {
                if self.exit_code.is_none() {
                    self.exit_code = Some(None);
                    cx.emit(TerminalEvent::Exited(None));
                }
                cx.notify();
            }
            AlacEvent::MouseCursorDirty | AlacEvent::CursorBlinkingChange => {}
        }
    }

    /// Send raw bytes to the program, as Glasscode (not the person: their keys come through the
    /// key handler). An Enter in them ends the line the person was typing, as far as the words
    /// ledger knows.
    pub fn write(&mut self, bytes: impl Into<Cow<'static, [u8]>>, cx: &mut Context<Self>) {
        let bytes = bytes.into();
        if bytes.contains(&b'\r') {
            if let Some(watch) = &mut self.input {
                watch.line.clear();
            }
        }
        self.send(bytes, cx);
    }

    /// Send raw bytes (keystrokes, pasted text) to the program.
    fn send(&mut self, bytes: impl Into<Cow<'static, [u8]>>, cx: &mut Context<Self>) {
        if self.exit_code.is_some() {
            return;
        }
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            term.selection = None;
        }
        self.notifier.notify(bytes);
        cx.notify();
    }

    /// Visible text plus scrollback, used for handoff summaries and search.
    pub fn text_tail(&self, max_lines: usize) -> String {
        grid_tail(&self.term.lock(), max_lines, false)
    }

    /// For reading what is typed in a program's input box: rows the terminal wrapped (a line
    /// longer than the screen is wide) joined back into one, dimmed text (a suggestion the
    /// program shows in an empty box) left out, and nothing right of where the box's rules end
    /// on its rows: Claude draws its companion (`/buddy`) there, beside the box.
    pub fn text_tail_typed(&self, max_lines: usize) -> String {
        grid_tail(&self.term.lock(), max_lines, true)
    }

    fn set_size(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        let grid_changed = size.cols != self.size.cols || size.lines != self.size.lines;
        self.size = size;
        if grid_changed {
            self.term.lock().resize(size);
            self.notifier.on_resize(size.window_size());
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Its characters come to `replace_text_in_range`; writing it here too would double it.
        if keys::typed_by_system(event, cfg!(windows)) {
            return;
        }
        let mode = *self.term.lock().mode();
        if let Some(bytes) = keys::for_key_down(event, mode) {
            self.last_typed = Some(std::time::Instant::now());
            self.person_key(&bytes);
            self.send(bytes, cx);
            cx.stop_propagation();
        }
    }

    /// Debug builds' journeys (`GLASSCODE_DEBUG_KEYS`): `text` as the person's typed text, as the
    /// window's input handler takes it.
    #[cfg(debug_assertions)]
    pub fn debug_person_types(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(bytes) = self.typed.commit(text) {
            self.last_typed = Some(std::time::Instant::now());
            self.person_text(text, false);
            self.send(bytes, cx);
        }
        cx.notify();
    }

    /// Debug builds' journeys: the person's Return key, as `on_key_down` takes it.
    #[cfg(debug_assertions)]
    pub fn debug_person_enter(&mut self, cx: &mut Context<Self>) {
        self.last_typed = Some(std::time::Instant::now());
        self.person_key(b"\r");
        self.send(&b"\r"[..], cx);
        cx.notify();
    }

    /// The text selected in the terminal, as the copy key would copy it.
    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|text| !text.trim().is_empty()).map(|text| unwrap_lines(&text, self.size.cols))
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.term.lock().selection_to_string();
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(unwrap_lines(&text, self.size.cols)));
        }
    }

    /// Cmd+V: copied files and images become their paths (see [`files`]); text is typed.
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let incoming = files::from_clipboard(&item);
        if !incoming.is_empty() {
            self.put_files(incoming, true, cx);
        } else if let Some(text) = item.text() {
            self.person_text(&text, true);
            self.paste_text(&text, cx);
        }
    }

    /// Files dropped on the terminal (from Finder, a screenshot's thumbnail, …).
    fn drop_paths(&mut self, paths: &gpui::ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.put_files(paths.paths().iter().cloned().map(files::Incoming::Path).collect(), true, cx);
    }

    /// Type the paths of pasted or dropped files (saved or sent to the server first).
    pub fn paste_files(&mut self, incoming: Vec<files::Incoming>, cx: &mut Context<Self>) {
        self.put_files(incoming, false, cx);
    }

    /// `by_person`: pasted or dropped on this view, so the paths are part of their line (as
    /// pasted text).
    fn put_files(&mut self, incoming: Vec<files::Incoming>, by_person: bool, cx: &mut Context<Self>) {
        self.last_typed = Some(std::time::Instant::now());
        let target = self.files.clone();
        let task = cx.background_spawn(async move { files::prepare_all(incoming, &target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(text) => {
                    if by_person {
                        this.person_text(&text, true);
                    }
                    this.paste_text(&text, cx)
                }
                Err(error) => cx.emit(TerminalEvent::Notice(format!("{error:#}"))),
            });
        })
        .detach();
    }

    pub(crate) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.last_typed = Some(std::time::Instant::now());
        self.paste_as_glasscode(text, cx);
    }

    /// A paste Glasscode makes itself (a queued message, `ci_fix::deliver`): it is not the person
    /// typing, so the session's next message does not wait for them to stop
    /// (`delivery_session::QUIET_TYPING_MS`).
    pub(crate) fn paste_as_glasscode(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let payload = if bracketed {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        // Text, not an Enter: the line the person types goes on (a bracketed paste never submits).
        self.send(payload.into_bytes(), cx);
    }

    fn clear_scrollback(&mut self, _: &ClearScrollback, _: &mut Window, cx: &mut Context<Self>) {
        self.term.lock().grid_mut().clear_history();
        cx.notify();
    }

    fn grid_point(&self, position: Point<Pixels>) -> (GridPoint, Side) {
        let term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let x = f32::from(position.x - self.origin.x).max(0.);
        let y = f32::from(position.y - self.origin.y).max(0.);
        let cell_width = f32::from(self.size.cell_width);
        let col_f = x / cell_width;
        let col = (col_f as usize).min(self.size.cols.saturating_sub(1));
        let side = if col_f.fract() < 0.5 { Side::Left } else { Side::Right };
        let row = ((y / f32::from(self.size.line_height)) as usize)
            .min(self.size.lines.saturating_sub(1));
        (GridPoint::new(Line(row as i32 - offset), Column(col)), side)
    }

    /// Whether a left click goes to the program instead of selecting. Programs that track the
    /// mouse (tmux, which Glasscode runs with `mouse on` for scrolling, and some agents' screens)
    /// would otherwise take every drag, and text could never be selected: a drag always
    /// selects here, and Option+click reaches the program.
    fn mouse_reporting(&self, alt: bool) -> bool {
        alt && self.term.lock().mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report_mouse(&mut self, button: u8, position: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        let (point, _) = self.grid_point(position);
        let offset = self.term.lock().grid().display_offset() as i32;
        let line = point.line.0 + offset + 1;
        let col = point.column.0 + 1;
        let suffix = if pressed { 'M' } else { 'm' };
        self.notifier
            .notify(format!("\x1b[<{button};{col};{line}{suffix}").into_bytes());
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.mouse_reporting(event.modifiers.alt) {
            self.report_mouse(0, event.position, true, cx);
            return;
        }
        let (point, side) = self.grid_point(event.position);
        let ty = match event.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.lock().selection = Some(Selection::new(ty, point, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if self.mouse_reporting(event.modifiers.alt) {
            if self.term.lock().mode().contains(TermMode::MOUSE_DRAG) {
                self.report_mouse(32, event.position, true, cx);
            }
            return;
        }
        if !self.selecting {
            return;
        }
        let (point, side) = self.grid_point(event.position);
        if let Some(selection) = self.term.lock().selection.as_mut() {
            selection.update(point, side);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.mouse_reporting(event.modifiers.alt) {
            self.report_mouse(0, event.position, false, cx);
            return;
        }
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            term.selection = None;
        }
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.size.line_height;
        self.scroll_remainder += event.delta.pixel_delta(line_height).y;
        let lines = (self.scroll_remainder / line_height) as i32;
        if lines == 0 {
            return;
        }
        self.scroll_remainder -= line_height * lines as f32;
        let mode = *self.term.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
            let button = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs().min(10) {
                self.report_mouse(button, event.position, true, cx);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { "A" } else { "B" };
            let prefix = if mode.contains(TermMode::APP_CURSOR) { "\x1bO" } else { "\x1b[" };
            let bytes = format!("{prefix}{key}").repeat(lines.unsigned_abs() as usize);
            self.notifier.notify(bytes.into_bytes());
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }
}

/// Windows only (see `render`): the text Windows types as characters. That is the text of the keys
/// `on_key_down` leaves to it (see [`keys::typed_by_system`]), `SendInput` characters (a
/// `VK_PACKET` never comes as a key-down), and what an IME, the emoji panel or dictation commits.
/// The terminal holds no text of its own, so there are no ranges to read or select.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // Windows places the IME's windows from this and `bounds_for_range`.
        let end = self
            .typed
            .composing()
            .map_or(0, |text| text.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.typed
            .composing()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.typed.compose("");
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(bytes) = self.typed.commit(text) {
            self.last_typed = Some(std::time::Instant::now());
            self.person_text(text, false);
            self.send(bytes, cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.typed.compose(new_text);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The cell of the cursor, where the composed text shows: the IME's candidates open there.
        let term = self.term.lock();
        let cursor = term.grid().cursor.point;
        let row = cursor.line.0 + term.grid().display_offset() as i32;
        Some(Bounds::new(
            point(
                self.origin.x + self.size.cell_width * cursor.column.0 as f32,
                self.origin.y + self.size.line_height * row as f32,
            ),
            size(self.size.cell_width, self.size.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Copied text without the line breaks a program put in only because the line was full (tmux
/// and full-screen programs draw a long link as rows of the terminal's width): a full row that
/// ends in text and is followed by text joins the next. Box-drawing rows stay as they are.
fn unwrap_lines(text: &str, cols: usize) -> String {
    let boxy = |c: char| ('\u{2500}'..='\u{257F}').contains(&c);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len());
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        let Some(next) = lines.get(i + 1) else { break };
        let full = line.chars().count() >= cols && cols > 0;
        let joins = full
            && line.chars().last().is_some_and(|c| !c.is_whitespace() && !boxy(c))
            && next.chars().next().is_some_and(|c| !c.is_whitespace() && !boxy(c));
        if !joins {
            out.push('\n');
        }
    }
    out
}

/// The last `max_lines` rows of `term` as text, a line each ([`TerminalView::text_tail`]), or
/// read as a program's input box is read (`typed`, [`TerminalView::text_tail_typed`]).
fn grid_tail<T>(term: &Term<T>, max_lines: usize, typed: bool) -> String {
    let grid = term.grid();
    let top = grid.topmost_line().0;
    let bottom = grid.bottommost_line().0;
    let start = (bottom - max_lines as i32 + 1).max(top);
    let columns = grid.columns();
    // The input box's rows (its two rules and what is between them), and its last column.
    let rows: Vec<i32> = (start..=bottom).collect();
    let input_box = typed.then(|| input_box_span(rows.iter().map(|&line| (0..columns).map(move |col| grid[Line(line)][Column(col)].c)))).flatten();
    // What stands right of the box on its rows is Claude's companion. It is drawn in one colour, and
    // so is the small one that visits it, which stands over the end of the box and touches it.
    let colour = |line: i32, col: usize| {
        let cell = &grid[Line(line)][Column(col)];
        (!cell.c.is_whitespace() && cell.fg != Color::Named(NamedColor::Foreground)).then_some(cell.fg)
    };
    let mut companion = Vec::new();
    if let Some((first, end, last)) = input_box {
        for (i, &line) in rows.iter().enumerate().take(end + 1).skip(first) {
            companion.extend((last + 1..columns).filter_map(|col| colour(line, col)));
            if first < i && i < end && last + 1 < columns && colour(line, last + 1).is_some() {
                companion.extend(colour(line, last));
            }
        }
    }
    let mut out = String::new();
    for (i, &line) in rows.iter().enumerate() {
        let row = &grid[Line(line)];
        // Right of the box on its rows is not the box: Claude's companion sits there.
        let last = match input_box {
            Some((first, end, last)) if (first..=end).contains(&i) => last + 1,
            _ => columns,
        };
        let mut text = String::new();
        for col in 0..last {
            let cell = &row[Column(col)];
            let of_companion = || matches!(input_box, Some((first, end, last)) if first < i && i < end && col + REACH > last) && companion.contains(&cell.fg);
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                text.push(if typed && (cell.flags.contains(Flags::DIM) || of_companion()) { ' ' } else { cell.c });
            }
        }
        let wrapped = typed && columns > 0 && row[Column(columns - 1)].flags.contains(Flags::WRAPLINE);
        if wrapped {
            out.push_str(&text);
        } else {
            out.push_str(text.trim_end());
            out.push('\n');
        }
    }
    out
}

/// How many of the box's last columns Claude's companion and its visitor can stand over: 6 as seen.
const REACH: usize = 12;

/// Where a program's input box is among `rows` (each row's characters, a cell each): the indexes
/// of its two rules (the last two rows with at least 20 cells of `─`, as `ci_fix::prompt_box` finds
/// them) and the last column the box takes, where the rule that goes further ends. A rule is as long
/// as its longest run: Claude writes a session's name into the upper one. Claude Code 2.1.355 draws
/// its companion (`/buddy`) right of the box on the same rows, in a colour of its own, not dimmed.
fn input_box_span(rows: impl Iterator<Item = impl Iterator<Item = char>>) -> Option<(usize, usize, usize)> {
    // Each rule row, and the column its longest run of `─` ends at.
    let rules: Vec<(usize, usize)> = rows
        .enumerate()
        .filter_map(|(i, row)| {
            let (mut cells, mut run, mut longest, mut end) = (0, 0, 0, 0);
            for (col, c) in row.enumerate() {
                run = if c == '─' { run + 1 } else { 0 };
                cells += usize::from(c == '─');
                if run > longest {
                    (longest, end) = (run, col);
                }
            }
            (cells >= 20).then_some((i, end))
        })
        .collect();
    let [.., (top, top_end), (bottom, bottom_end)] = rules[..] else { return None };
    Some((top, bottom, top_end.max(bottom_end)))
}

#[cfg(test)]
mod box_tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    /// A 120 by 40 terminal that took `bytes`, read as an input box is read.
    fn typed(bytes: &str) -> String {
        let mut term = Term::new(Config::default(), &TermSize::new(120, 40), VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut term, bytes.as_bytes());
        grid_tail(&term, 60, true)
    }

    /// Claude Code 2.1.355's box on a 120-column screen with its companion beside it, as captured
    /// (the box's rows from `first`): a rule 106 cells long, then Stamp drawn by cursor moves in
    /// plain green, its name in grey.
    fn screen(first: usize, lines: &[&str]) -> String {
        let rule = "─".repeat(106);
        let mut out = format!("\x1b[{first};1H{rule}\r\n");
        for line in lines {
            out.push_str(&format!("\x1b[m{line}\r\n"));
        }
        out.push_str(&format!("{rule}\r\n  ⏵⏵ auto mode on (shift+tab to cycle)"));
        let owl = 40 - 4;
        out.push_str(&format!(
            "\x1b[{owl};110H\x1b[38;2;78;186;101m.-----.\x1b[{};109H((◉)v(◉))\x1b[{};109H(\\\u{a0}'\u{a0}'\u{a0}/)\x1b[{};110H`-m-m-´\x1b[40;111H\x1b[38;2;168;168;168m\u{a0}Stamp\u{a0}\x1b[m",
            owl + 1,
            owl + 2,
            owl + 3
        ));
        out
    }

    #[test]
    fn the_companion_beside_claudes_box_is_not_in_it() {
        // An empty box: its suggestion is dimmed; the owl is not.
        let empty = typed(&screen(37, &["❯\u{a0}\x1b[2mTry \"refactor AppModel.swift\"\x1b[m"]));
        // The owl's rows beside the box are cut; its name under the footer is not in the box.
        assert!(!empty.contains("(◉)") && !empty.contains("/)") && !empty.contains("-m-m-"), "{empty}");
        assert_eq!(crate::ci_fix::prompt_box(&empty).as_deref(), Some(""), "{empty}");
        // Typed words, and two lines.
        assert_eq!(crate::ci_fix::prompt_box(&typed(&screen(37, &["❯ fix the token refresh"]))).as_deref(), Some("fix the token refresh"));
        assert_eq!(crate::ci_fix::prompt_box(&typed(&screen(36, &["❯ fix the token refresh", "  and run the tests"]))).as_deref(), Some("fix the token refresh and run the tests"));
        // Wide letters take two cells each: the box ends at the same column.
        assert_eq!(crate::ci_fix::prompt_box(&typed(&screen(37, &["❯ 日本語のテストを直して"]))).as_deref(), Some("日本語のテストを直して"));
        // The rows above the box are read whole.
        let above = typed(&format!("\x1b[10;1H{}\x1b[10;110Hthe end of a line{}", "a".repeat(100), screen(37, &["❯ hi"])));
        assert!(above.contains("the end of a line"), "{above}");
    }

    /// Claude writes a session's name into the box's upper rule: what is typed past the name is
    /// still in the box, and the companion still is not.
    #[test]
    fn a_name_in_the_rule_does_not_cut_the_box() {
        let words = "a message that is longer than the first part of the rule, which the name of the session ends";
        for name in [(60, 36), (2, 94), (94, 2)] {
            let rule = format!("{} my name {}", "─".repeat(name.0), "─".repeat(name.1 + 1));
            let named = screen(37, &[&format!("❯ {words}")]).replacen(&"─".repeat(106), &rule, 1);
            let read = typed(&named);
            assert_eq!(crate::ci_fix::prompt_box(&read).as_deref(), Some(words), "{read}");
        }
    }

    /// A small white one visits Stamp now and then. It stands over the end of the box, and Stamp
    /// moves to the box's edge (as captured, in two places).
    #[test]
    fn a_visitor_over_the_box_is_not_in_it() {
        let (white, green) = ("\x1b[38;2;255;255;255m", "\x1b[38;2;78;186;101m");
        let visit = |body: usize, col: usize| {
            format!(
                "\x1b[{};{}H{white}.-.   {green}.-----.\x1b[{};{}H{white}((◉))\x1b[{};{}H{green}((◉)v(◉)) \x1b[{};{}H{white}`-´\\_{green}(\\\u{a0}'\u{a0}'\u{a0}/) \x1b[m",
                body - 2,
                col + 1,
                body - 1,
                col,
                body - 1,
                col + 6,
                body,
                col + 1
            )
        };
        let read = |first: usize, lines: &[&str], col: usize| crate::ci_fix::prompt_box(&typed(&format!("{}{}", screen(first, lines), visit(first + lines.len(), col))));
        for col in [101, 102] {
            assert_eq!(read(37, &["❯ fix the token refresh"], col).as_deref(), Some("fix the token refresh"));
            assert_eq!(read(37, &["❯\u{a0}\x1b[2mTry \"refactor AppModel.swift\"\x1b[m"], col).as_deref(), Some(""));
            assert_eq!(read(34, &["❯ fix the token refresh", "  run the tests", "  then push", "  and tell me"], col).as_deref(), Some("fix the token refresh run the tests then push and tell me"));
            // Words of the companion's colour are words, away from its reach.
            assert_eq!(read(37, &["❯ \x1b[38;2;78;186;101m/compact\x1b[m the plan"], col).as_deref(), Some("/compact the plan"));
        }
    }

    #[test]
    fn a_box_without_a_companion_reads_as_before() {
        let rule = "─".repeat(40);
        assert_eq!(crate::ci_fix::prompt_box(&typed(&format!("{rule}\r\n❯ half a sentence\r\n{rule}\r\n"))).as_deref(), Some("half a sentence"));
        // An old Claude's framed box: its right side is past the rule's end and is no text anyway.
        let framed = format!("╭{}╮\r\n│ > a framed box{}│\r\n╰{}╯\r\n", "─".repeat(40), " ".repeat(25), "─".repeat(40));
        assert_eq!(crate::ci_fix::prompt_box(&typed(&framed)).as_deref(), Some("a framed box"));
        // No box at all: nothing is cut.
        assert!(typed("a line of output that runs on").contains("runs on"));
    }
}

#[cfg(test)]
mod copy_tests {
    #[test]
    fn a_long_link_copies_in_one_piece() {
        let url = "https://claude.com/cai/oauth/authorize?code=true&client_id=9d1c250a";
        let (a, b) = url.split_at(30);
        assert_eq!(super::unwrap_lines(&format!("{a}\n{b}"), 30), url);
        assert_eq!(super::unwrap_lines("short line\nnext", 30), "short line\nnext");
        let rule = "─".repeat(30);
        assert_eq!(super::unwrap_lines(&format!("{rule}\nTitle"), 30), format!("{rule}\nTitle"));
    }
}

#[cfg(all(test, windows))]
mod spawn_tests {
    use super::*;

    /// The exit code of the default shell that runs `script` in a terminal, or None when it did
    /// not stop in time.
    fn shell_exit_code(script: &str, cwd: PathBuf, env: HashMap<String, String>) -> Option<i32> {
        shell_exit_code_after(script, cwd, env, Vec::new())
    }

    /// The same, with `input` typed into the terminal as it starts.
    fn shell_exit_code_after(
        script: &str,
        cwd: PathBuf,
        env: HashMap<String, String>,
        input: Vec<u8>,
    ) -> Option<i32> {
        let shell = glasscode_core::sys::default_shell();
        let args = shell
            .command_args
            .into_iter()
            .chain([script.to_string()])
            .collect();
        let spec = SpawnSpec {
            program: shell.program,
            args,
            cwd,
            env,
        };
        exit_code(spec, input)
    }

    /// The exit code of `spec` started in a terminal, as a session starts, with `input` typed as
    /// it starts; None when it did not stop in time.
    fn exit_code(spec: SpawnSpec, input: Vec<u8>) -> Option<i32> {
        let prepared = prepare(spec).expect("the terminal starts");
        if !input.is_empty() {
            prepared.notifier.notify(input);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut code = None;
        while std::time::Instant::now() < deadline {
            match prepared.rx.try_recv() {
                Ok(AlacEvent::ChildExit(status)) => {
                    code = status.code();
                    break;
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        let _ = prepared.notifier.0.send(Msg::Shutdown);
        code
    }

    #[test]
    fn the_terminal_knows_the_process_of_its_program() {
        // The shell ends by itself in a moment, also when an assertion fails.
        let shell = glasscode_core::sys::default_shell();
        let args = shell
            .command_args
            .iter()
            .cloned()
            .chain(["Start-Sleep -Milliseconds 1500; exit 3".to_string()])
            .collect();
        let spec = SpawnSpec {
            program: shell.program.clone(),
            args,
            cwd: std::env::temp_dir(),
            env: HashMap::new(),
        };
        let prepared = prepare(spec).expect("the terminal starts");
        let pid = prepared.child_pid.expect("the terminal knows its program");
        let found = glasscode_core::sys::processes()
            .into_iter()
            .find(|p| p.pid == pid);
        let _ = prepared.notifier.0.send(Msg::Shutdown);
        let found = found.expect("the program of the terminal runs");
        // The shell itself, which this process started through the pseudo console.
        let program = std::path::Path::new(&shell.program).file_name().unwrap();
        assert!(
            program.eq_ignore_ascii_case(&found.name),
            "{found:?} is not {program:?}"
        );
        assert_eq!(found.parent, std::process::id(), "{found:?}");
    }

    #[test]
    fn the_default_shell_runs_in_a_terminal() {
        assert_eq!(
            shell_exit_code("exit 3", std::env::temp_dir(), HashMap::new()),
            Some(3)
        );
    }

    #[test]
    fn a_shell_starts_in_a_folder_with_a_space_and_knows_the_terminal() {
        // As a worktree below a profile folder such as C:\Users\Ada Lovelace.
        let made =
            std::env::temp_dir().join(format!("glasscode terminal test {}", std::process::id()));
        std::fs::create_dir_all(&made).unwrap();
        // The folder by its long name: TEMP can hold a short 8.3 name (C:\Users\RUNNER~1 on the
        // CI runner), and PowerShell gives its location by the long one.
        let dir = glasscode_core::sys::clean_path(&made.canonicalize().unwrap());
        let here = dir.to_string_lossy().replace('\'', "''");
        let env = HashMap::from([(
            "GLASSCODE_WORKTREE".to_string(),
            dir.to_string_lossy().into_owned(),
        )]);
        let script = format!(
            "if ((Get-Location).Path -ne '{here}') {{ exit 1 }}; \
             if ($env:TERM -ne 'xterm-256color' -or $env:COLORTERM -ne 'truecolor' -or $env:TERM_PROGRAM -ne 'Glasscode') {{ exit 2 }}; \
             if ($env:GLASSCODE_WORKTREE -ne '{here}') {{ exit 4 }}; exit 3"
        );
        let code = shell_exit_code(&script, dir.clone(), env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            code,
            Some(3),
            "1: work folder, 2: terminal variables, 4: session variable"
        );
    }

    #[test]
    fn text_windows_types_reaches_the_program_as_typed() {
        // What an IME, the emoji panel and a dead key commit, then Enter from the key-down handler.
        let typed = "日本語 😀 é";
        let mut input = keys::TypedText::default().commit(typed).unwrap();
        input.extend(b"\r");
        let script = format!("if ((Read-Host) -eq '{typed}') {{ exit 3 }} else {{ exit 1 }}");
        assert_eq!(
            shell_exit_code_after(&script, std::env::temp_dir(), HashMap::new(), input),
            Some(3)
        );
    }

    #[test]
    fn a_program_in_a_folder_with_a_space_starts_with_its_arguments_whole() {
        // As `node.exe` in `C:\Program Files\nodejs`, `pwsh.exe` in `C:\Program Files\PowerShell\7`,
        // or an agent below a profile folder such as `C:\Users\Ada Lovelace`.
        let base = std::env::temp_dir().join(format!("glasscode-spawn-{}", std::process::id()));
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let spec =
            |program: &std::path::Path, args: &[&str], env: HashMap<String, String>| SpawnSpec {
                program: program.to_string_lossy().into_owned(),
                args: args.iter().map(|a| a.to_string()).collect(),
                cwd: base.clone(),
                env,
            };

        // Windows tries `<base>\glasscode.exe` first for an unquoted `<base>\glasscode programs\…`.
        let programs = base.join("glasscode programs");
        std::fs::create_dir_all(&programs).unwrap();
        let cmd = programs.join("cmd.exe");
        std::fs::copy(system.join("cmd.exe"), &cmd).unwrap();
        std::fs::copy(system.join("where.exe"), base.join("glasscode.exe")).unwrap();
        let started = exit_code(spec(&cmd, &["/c", "exit 7"], HashMap::new()), Vec::new());

        // A program reads its own path and each argument as they were given: a copy of this test
        // program runs `write_the_arguments`, which writes what it got.
        let tools = base.join("other tools");
        std::fs::create_dir_all(&tools).unwrap();
        let probe = tools.join("glasscode-probe.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &probe).unwrap();
        let written = base.join("arguments.txt");
        let args = [
            "terminal::spawn_tests::write_the_arguments",
            "--exact",
            "--ignored",
            "two words",
        ];
        let env = HashMap::from([(
            "GLASSCODE_TEST_ARGUMENTS".to_string(),
            written.to_string_lossy().into_owned(),
        )]);
        let probed = exit_code(spec(&probe, &args, env), Vec::new());
        let seen = std::fs::read_to_string(&written).unwrap_or_default();

        let _ = std::fs::remove_dir_all(&base);
        let program = probe.to_string_lossy();
        let expected: Vec<&str> = [program.as_ref()].into_iter().chain(args).collect();
        assert_eq!(
            (started, probed, seen.lines().collect::<Vec<_>>()),
            (Some(7), Some(0), expected),
            "cmd /c exit 7 (2: Windows started <base>\\glasscode.exe in its place); the probe's \
             exit code and the arguments it got"
        );
    }

    /// Run by the test above from a copy of this test program: writes the arguments it got, one
    /// on each line, to the file `GLASSCODE_TEST_ARGUMENTS` names.
    #[test]
    #[ignore = "a helper the test above runs"]
    fn write_the_arguments() {
        if let Some(file) = std::env::var_os("GLASSCODE_TEST_ARGUMENTS") {
            std::fs::write(file, std::env::args().collect::<Vec<_>>().join("\n")).unwrap();
        }
    }
}

/// Everything the paint pass needs, computed once per frame while the grid is locked.
struct Frame {
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, CursorShape, bool)>,
    /// An IME's text not typed yet, over the cursor (only Windows composes; see `TypedText`).
    composing: Option<(Point<Pixels>, ShapedLine)>,
    line_height: Pixels,
}

#[derive(Clone, PartialEq)]
struct RunStyle {
    color: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn mono_font(bold: bool, italic: bool) -> Font {
    let mut f = font(crate::theme::MONO_FONT.family());
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f = f.italic();
    }
    f
}

fn prepaint_terminal(
    view: &gpui::Entity<TerminalView>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Frame {
    let font_size = px(crate::theme::terminal_font_size());
    let text_system = window.text_system().clone();
    let font_id = text_system.resolve_font(&mono_font(false, false));
    let cell_width = text_system
        .advance(font_id, font_size, 'm')
        .map(|advance| advance.width)
        .unwrap_or(px(8.));
    let line_height = px((f32::from(font_size) * LINE_HEIGHT_RATIO).round());
    let cols = ((f32::from(bounds.size.width) / f32::from(cell_width)) as usize).max(10);
    let lines = ((f32::from(bounds.size.height) / f32::from(line_height)) as usize).max(4);
    let focused = view.read(cx).focus.is_focused(window);
    view.update(cx, |view, _| {
        view.origin = bounds.origin;
        view.set_size(GridSize {
            cols,
            lines,
            cell_width,
            line_height,
        });
        // A composition goes on where the keyboard went; it must not show here again later.
        if !focused {
            view.typed.compose("");
        }
    });
    let composing = view.read(cx).typed.composing().map(str::to_string);

    let term = view.read(cx).term.clone();
    let term = term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let overrides = content.colors;
    let default_bg = colors::background();
    let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR)
        && content.cursor.shape != CursorShape::Hidden
        && offset == 0;
    let cursor_point = content.cursor.point;
    // The default (block) cursor takes the shape chosen in Themes; a program's own stays.
    let cursor_shape = match (content.cursor.shape, crate::theme::cursor_style()) {
        (CursorShape::Block, glasscode_core::model::CursorStyle::Bar) => CursorShape::Beam,
        (CursorShape::Block, glasscode_core::model::CursorStyle::Underline) => CursorShape::Underline,
        (shape, _) => shape,
    };
    let selection = content.selection;

    let mut backgrounds: Vec<(Bounds<Pixels>, Hsla)> = Vec::new();
    let mut frame_lines = Vec::new();

    // Current run being accumulated for the row: start column, text, style.
    let mut row_runs: Vec<(usize, String, RunStyle)> = Vec::new();
    let mut current_row: Option<i32> = None;

    let flush_row = |row: i32,
                     runs: &mut Vec<(usize, String, RunStyle)>,
                     out: &mut Vec<(Point<Pixels>, ShapedLine)>| {
        for (col, text, style) in runs.drain(..) {
            if text.trim().is_empty() && !style.underline && !style.strike {
                continue;
            }
            let run = TextRun {
                len: text.len(),
                font: mono_font(style.bold, style.italic),
                color: style.color,
                background_color: None,
                underline: style.underline.then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(style.color),
                    wavy: false,
                }),
                strikethrough: style.strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(style.color),
                }),
            };
            let wide = text.chars().count() == 1
                && text.chars().next().is_some_and(|c| unicode_wide(c));
            let shaped = text_system.shape_line(
                SharedString::from(text),
                font_size,
                &[run],
                if wide { None } else { Some(cell_width) },
            );
            let origin = point(
                bounds.origin.x + cell_width * col as f32,
                bounds.origin.y + line_height * row as f32,
            );
            out.push((origin, shaped));
        }
    };

    // The last cell's colours and what its text was drawn in: a row is mostly runs of one pair.
    let mut last_text = None;
    for indexed in content.display_iter {
        let row = indexed.point.line.0 + offset;
        let col = indexed.point.column.0;
        if current_row != Some(row) {
            if let Some(prev) = current_row {
                flush_row(prev, &mut row_runs, &mut frame_lines);
            }
            current_row = Some(row);
        }
        let cell = &indexed.cell;
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }

        let mut fg_color = cell.fg;
        if cell.flags.contains(Flags::BOLD) {
            fg_color = colors::brighten(fg_color);
        }
        let mut fg = colors::resolve(fg_color, overrides);
        let mut bg = colors::resolve(cell.bg, overrides);
        let (faint, inverse) = (cell.flags.contains(Flags::DIM), cell.flags.contains(Flags::INVERSE));
        if faint {
            // Toward the cell's own background, which is not the default one in a painted box.
            fg = colors::dimmed(fg, bg);
        }
        if inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        let is_selected = selection.is_some_and(|s| s.contains(indexed.point));
        if is_selected {
            bg = colors::selection();
        }
        // The text reads on the background it is drawn on (see `colors`): a light grey hint a
        // program chose for a dark terminal is darkened on a light ground, and the other way.
        {
            let ours = is_selected || colors::from_theme(cell.fg) || colors::from_theme(cell.bg);
            let key = (fg, bg, colors::glyph(cell.c), faint && !inverse, ours);
            fg = match last_text {
                Some((last, color)) if last == key => color,
                _ => {
                    let color = colors::text_on(fg, bg, key.2, key.3, ours, bg == default_bg);
                    last_text = Some((key, color));
                    color
                }
            };
        }
        let is_cursor = show_cursor && indexed.point == cursor_point;
        if is_cursor && focused && cursor_shape == CursorShape::Block {
            fg = default_bg;
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }

        let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
        if bg != default_bg || is_selected {
            let cell_bounds = Bounds::new(
                point(
                    bounds.origin.x + cell_width * col as f32,
                    bounds.origin.y + line_height * row as f32,
                ),
                size(cell_width * width, line_height),
            );
            let color = colors::to_hsla(bg);
            match backgrounds.last_mut() {
                Some((last, last_color))
                    if *last_color == color
                        && last.origin.y == cell_bounds.origin.y
                        && (last.origin.x + last.size.width - cell_bounds.origin.x).abs()
                            < px(0.5) =>
                {
                    last.size.width += cell_bounds.size.width;
                }
                _ => backgrounds.push((cell_bounds, color)),
            }
        }

        let style = RunStyle {
            color: colors::to_hsla(fg),
            bold: cell.flags.contains(Flags::BOLD),
            italic: cell.flags.contains(Flags::ITALIC),
            underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            strike: cell.flags.contains(Flags::STRIKEOUT),
        };
        let mut text = String::new();
        text.push(if cell.c == '\t' { ' ' } else { cell.c });
        if let Some(extra) = cell.zerowidth() {
            text.extend(extra.iter());
        }
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        match row_runs.last_mut() {
            Some((start, run_text, run_style))
                if !wide
                    && *run_style == style
                    && *start + run_text.chars().filter(|c| !is_zero_width(*c)).count() == col
                    && !run_text.chars().any(unicode_wide) =>
            {
                run_text.push_str(&text);
            }
            _ => row_runs.push((col, text, style)),
        }
    }
    if let Some(row) = current_row {
        flush_row(row, &mut row_runs, &mut frame_lines);
    }

    let cursor = show_cursor.then(|| {
        let row = cursor_point.line.0 + offset;
        let cursor_bounds = Bounds::new(
            point(
                bounds.origin.x + cell_width * cursor_point.column.0 as f32,
                bounds.origin.y + line_height * row as f32,
            ),
            size(cell_width, line_height),
        );
        (cursor_bounds, cursor_shape, focused)
    });
    let composing = composing.map(|text| {
        let color = colors::to_hsla(colors::foreground());
        let run = TextRun {
            len: text.len(),
            font: mono_font(false, false),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        };
        let origin = point(
            bounds.origin.x + cell_width * cursor_point.column.0 as f32,
            bounds.origin.y + line_height * (cursor_point.line.0 + offset) as f32,
        );
        (
            origin,
            text_system.shape_line(SharedString::from(text), font_size, &[run], None),
        )
    });

    Frame {
        backgrounds,
        lines: frame_lines,
        cursor,
        composing,
        line_height,
    }
}

fn is_zero_width(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036f | 0x200b..=0x200f | 0xfe00..=0xfe0f)
}

fn unicode_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff |
        0xfe30..=0xfe4f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1f64f |
        0x1f900..=0x1f9ff | 0x20000..=0x3fffd)
}

fn paint_terminal(frame: Frame, window: &mut Window, cx: &mut App) {
    for (bounds, color) in &frame.backgrounds {
        window.paint_quad(fill(*bounds, *color));
    }
    let cursor_color = colors::to_hsla(colors::cursor());
    if let Some((bounds, shape, focused)) = frame.cursor {
        if focused && shape == CursorShape::Block {
            window.paint_quad(fill(bounds, cursor_color));
        }
    }
    for (origin, line) in &frame.lines {
        let _ = line.paint(*origin, frame.line_height, TextAlign::Left, None, window, cx);
    }
    if let Some((bounds, shape, focused)) = frame.cursor {
        match shape {
            CursorShape::Beam => {
                let beam = Bounds::new(bounds.origin, size(px(2.), bounds.size.height));
                window.paint_quad(fill(beam, cursor_color));
            }
            CursorShape::Underline => {
                let underline = Bounds::new(
                    point(bounds.origin.x, bounds.origin.y + bounds.size.height - px(2.)),
                    size(bounds.size.width, px(2.)),
                );
                window.paint_quad(fill(underline, cursor_color));
            }
            CursorShape::Block if focused => {}
            _ => window.paint_quad(outline(bounds, cursor_color, BorderStyle::Solid)),
        }
    }
    if let Some((origin, line)) = frame.composing {
        let covered = Bounds::new(origin, size(line.width, frame.line_height));
        window.paint_quad(fill(covered, colors::to_hsla(colors::background())));
        let _ = line.paint(origin, frame.line_height, TextAlign::Left, None, window, cx);
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let input = view.clone();
        let focus = self.focus.clone();
        let bg = colors::to_hsla(colors::background());
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .bg(bg)
            .px_2()
            .pt_1()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_drop(cx.listener(Self::drop_paths))
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.bg(gpui::Hsla { a: 0.08, ..crate::theme::accent() }))
            .on_action(cx.listener(Self::clear_scrollback))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll_wheel(cx.listener(Self::scroll))
            .child(
                canvas(
                    move |bounds, window, cx| prepaint_terminal(&view, bounds, window, cx),
                    move |bounds, frame, window, cx| {
                        // Windows gives text it types as characters (an IME, the emoji panel, a
                        // dead key, `SendInput`) only to an input handler. macOS types every key
                        // from `on_key_down`, and its press-and-hold accents stay as they were.
                        if cfg!(windows) {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, input),
                                cx,
                            );
                        }
                        paint_terminal(frame, window, cx)
                    },
                )
                .size_full(),
            )
    }
}

impl TerminalView {
    pub fn focus_handle_clone(&self) -> FocusHandle {
        self.focus.clone()
    }
}
