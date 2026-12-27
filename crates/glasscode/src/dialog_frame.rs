//! The frame of every dialog: a box in the middle of the window, never larger than the window
//! less a margin. Its title and its buttons stay where they are and what is between them scrolls.
//! Which keys and presses close it is for the caller to say ([`Answers`]); the frame feels them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Entity, FocusHandle, Focusable as _, FontWeight, KeyDownEvent, MouseButton, Pixels, ScrollHandle, SharedString, Size,
    Stateful, Window, canvas, deferred, div, point, prelude::*, px, size,
};

use crate::text_area::TextArea;
use crate::text_input::TextInput;
use crate::{icons, theme, ui};

/// The widths there are, so that dialogs of one kind are of one width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// One question.
    Confirm,
    /// Fields to fill in.
    Form,
    /// A list, or several parts.
    Wide,
    /// What a session starts with. It takes a little more of a small window than the others.
    Large,
}

impl Width {
    fn at_100(self) -> f32 {
        match self {
            Width::Confirm => 440.,
            Width::Form => 600.,
            Width::Wide => 680.,
            Width::Large => 720.,
        }
    }

    /// The least room between a dialog and each edge of the window. It does not grow with the text:
    /// at 130 % the room is needed most.
    fn margin(self) -> f32 {
        if self == Width::Large { 16. } else { 24. }
    }

    /// What is in it changes its height at a press: it hangs from a place of its own, so that what
    /// was pressed stays under the pointer.
    fn hangs(self) -> bool {
        self == Width::Large
    }
}

/// The most a dialog is high, in a window that has more.
const HEIGHT: f32 = 760.;
/// Where one that hangs ([`Width::hangs`]) starts, as a part of the window's height, and how much it
/// needs under that. A window that has not that much has it at its top.
const HANGS_AT: f32 = 0.16;
const HANGS_WITH: f32 = 640.;

/// Where a dialog has its place: how wide it is and the most it is high, and how far from the top of
/// the window the place starts. It is in the middle of what is under that, or it hangs from there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub size: Size<Pixels>,
    pub top: Pixels,
}

/// The place in `window`. `caption` is the corner at the top right that the window's own buttons take
/// (Windows): they are over everything, so a dialog wide enough to reach them starts under them.
pub fn room(window: Size<Pixels>, width: Width, scale: f32, caption: Size<Pixels>) -> Room {
    let margin = px(width.margin());
    let wide = px(width.at_100() * scale).min(window.width - margin * 2.).max(px(0.));
    let reaches = caption.width > px(0.) && (window.width + wide) / 2. > window.width - caption.width;
    // One that hangs starts under the title bar in every window: it has no middle to keep.
    let under = caption.height > px(0.) && (reaches || width.hangs());
    let top = if under { margin.max(caption.height + px(4.)) } else { margin };
    let top = if width.hangs() { top.max((window.height * HANGS_AT).min(window.height - margin - px(HANGS_WITH * scale))) } else { top };
    Room { size: size(wide, px(HEIGHT * scale).min(window.height - top - margin).max(px(0.))), top }
}

/// The corner that the window's own buttons take.
pub(crate) fn caption() -> Size<Pixels> {
    if cfg!(windows) {
        size(theme::sz(crate::window_controls::BUTTON_WIDTH * 3. + crate::shell::INSET), theme::sz(crate::shell::INSET + crate::shell::TITLE_HEIGHT))
    } else {
        Size::default()
    }
}

/// A text field of a dialog.
#[derive(Clone)]
pub enum Field {
    Line(Entity<TextInput>),
    Area(Entity<TextArea>),
}

impl Field {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Field::Line(input) => input.read(cx).focus_handle_clone(),
            Field::Area(area) => area.read(cx).focus_handle(cx),
        }
    }

    /// Words of the person's own are in it.
    pub fn touched(&self, cx: &App) -> bool {
        match self {
            Field::Line(input) => input.read(cx).touched(),
            Field::Area(area) => area.read(cx).touched(),
        }
    }

    /// Where it was painted last.
    fn bounds(&self, cx: &App) -> Option<Bounds<Pixels>> {
        match self {
            Field::Line(input) => input.read(cx).bounds(),
            Field::Area(area) => area.read(cx).bounds(),
        }
    }
}

/// What an open dialog keeps from frame to frame.
pub struct Keeps {
    /// The keyboard is here while no field has it, so nothing typed reaches what is behind.
    pub focus: FocusHandle,
    /// The list that is open in the dialog, by its name (`Workspace::toggle_list`).
    list: Rc<Cell<Option<&'static str>>>,
    /// The field that gets the keyboard back from a list.
    back: Cell<Option<FocusHandle>>,
    scroll: ScrollHandle,
    /// The field that had the keyboard at the last frame.
    typed_in: RefCell<Option<FocusHandle>>,
    /// It opened, and no frame has shown it yet.
    arrives: Cell<bool>,
    /// The field with the keyboard has to come into view.
    reveal: Rc<Cell<bool>>,
    /// The first frame since it opened is on its way: a field out of view leaves the keyboard to the
    /// box, as the dialog opens from its top.
    first: Rc<Cell<bool>>,
    /// The room at the last frame: in another one the field may be out of view.
    room: Cell<Option<Room>>,
    /// Where its box is, as each frame lays it out: a message goes beside it (`notify_ui::ToastOverDialog`).
    pub card: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Keeps {
    pub fn new(cx: &App) -> Self {
        Keeps { focus: cx.focus_handle(), list: Rc::new(Cell::new(None)), back: Cell::new(None), scroll: ScrollHandle::new(), typed_in: RefCell::new(None), arrives: Cell::new(false), reveal: Rc::new(Cell::new(false)), first: Rc::new(Cell::new(false)), room: Cell::new(None), card: Rc::new(Cell::new(None)) }
    }

    /// The list that is open in it.
    pub fn list(&self) -> Option<&'static str> {
        self.list.get()
    }

    /// Opens the list `name`, or closes the one that is open. Whether one was.
    pub fn set_list(&self, name: Option<&'static str>) -> bool {
        self.list.replace(name).is_some()
    }

    /// A list that takes the keyboard opens: `field` has it again when the list goes, unless what
    /// was picked put it elsewhere.
    pub fn comes_back(&self, field: Option<FocusHandle>) {
        self.back.set(field);
    }

    /// The keyboard is on the box, or on the field that had it when the dialog was last drawn.
    pub fn has_keyboard(&self, window: &Window) -> bool {
        self.focus.is_focused(window) || self.typed_in.borrow().as_ref().is_some_and(|field| field.is_focused(window))
    }

    /// Another dialog opens: from its top, and the keyboard goes to it.
    pub fn opens(&self) {
        self.list.set(None);
        self.back.set(None);
        self.typed_in.take();
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.arrives.set(true);
        self.first.set(true);
        self.reveal.set(true);
        self.room.set(None);
    }
}

pub type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the frame passes on.
pub struct Answers {
    /// The ✕.
    pub close: Press,
    /// A press beside the box.
    pub beside: Press,
    /// Enter while no field and no button has the keyboard.
    pub enter: Press,
    /// A key without Ctrl, Alt or Cmd that the field with the keyboard does not take: whether it
    /// was for something in the dialog (the rows of a list).
    pub keys: Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App) -> bool>,
}

pub struct Frame {
    pub id: &'static str,
    pub title: SharedString,
    /// One line under the title; empty for none.
    pub subtitle: SharedString,
    pub width: Width,
    /// None for a question that its title and subtitle tell whole.
    pub body: Option<AnyElement>,
    /// What went wrong, or has to be known before the main button: it stays in view over the
    /// buttons (a `ui::notice`).
    pub notice: Option<AnyElement>,
    /// At the left of the buttons: a switch, or a few words.
    pub aside: Option<AnyElement>,
    /// The buttons, the main one last.
    pub buttons: Vec<AnyElement>,
    /// Its place among what lies over the window (`Deferred::with_priority`).
    pub layer: usize,
}

impl Frame {
    pub fn render(self, keeps: &Keeps, fields: Vec<Field>, answers: Answers, window: &mut Window, cx: &mut App) -> AnyElement {
        let handles: Vec<FocusHandle> = fields.iter().map(|field| field.focus_handle(cx)).collect();
        // As it opens, the keyboard goes to the field that asked for it, else to the first one,
        // else to the box.
        if keeps.arrives.take() && !handles.iter().any(|handle| handle.is_focused(window)) {
            window.focus(handles.first().unwrap_or(&keeps.focus), cx);
        }
        // The field that had it is no part of the dialog any more (another choice took its place).
        let now = window.focused(cx);
        let gone = keeps.typed_in.take().is_some_and(|had| now.as_ref() == Some(&had) && !handles.contains(&had));
        if gone {
            window.focus(&keeps.focus, cx);
        }
        if keeps.list.get().is_none() && let Some(back) = keeps.back.take() && keeps.focus.is_focused(window) && handles.contains(&back) {
            window.focus(&back, cx);
        }
        *keeps.typed_in.borrow_mut() = handles.iter().find(|handle| handle.is_focused(window)).cloned();
        let room = room(window.viewport_size(), self.width, theme::scale(), caption());
        if keeps.room.replace(Some(room)).is_some_and(|before| before != room) {
            keeps.reveal.set(true);
            // Its field may be out of view now.
            if keeps.set_list(None) {
                window.on_next_frame(|window, _| window.refresh());
            }
        }
        let Answers { close, beside, enter, keys } = answers;
        let head = div()
            .flex()
            .flex_none()
            .items_start()
            .gap_3()
            .pl_5()
            .pr_3()
            .pt_3()
            .pb(px(if self.body.is_some() { 6. } else { 16. }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .pt(theme::sz(3.))
                    .child(div().text_size(theme::sz(15.)).line_height(theme::sz(22.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text_strong()).line_clamp(2).child(self.title))
                    .when(!self.subtitle.is_empty(), |d| d.child(div().text_size(theme::sz(13.)).line_height(theme::sz(19.)).text_color(theme::muted()).line_clamp(3).child(self.subtitle))),
            )
            .child(ui::quiet_icon((self.id, 0usize), icons::CLOSE, "Close (Esc)").on_click(move |_, window, cx| close(window, cx)));
        let list = keeps.list.clone();
        let body = self.body.map(|body| {
            div()
                .relative()
                .flex()
                .flex_col()
                .min_h_0()
                // A list does not follow its field out of the dialog.
                .on_scroll_wheel(move |_, window, _| {
                    if list.take().is_some() {
                        window.refresh();
                    }
                })
                .child(ui::scroll_box("dialog-body", &keeps.scroll, div().flex().flex_col().flex_none().gap_4().px_5().py_3().child(body)))
                .child(revealer(fields, keeps))
        });
        let foot = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(theme::border())
            .children(self.aside.map(|aside| div().flex_1().min_w(theme::sz(200.)).child(aside)))
            .child(div().flex().flex_none().ml_auto().gap_2().children(self.buttons));
        let (own, order) = (keeps.focus.clone(), handles);
        let reveal = keeps.reveal.clone();
        let card = keeps.card.clone();
        deferred(
            div()
                .id(self.id)
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .when(!self.width.hangs(), |d| d.items_center())
                .when(self.width.hangs(), |d| d.items_start())
                .justify_center()
                .pt(room.top)
                .pb(px(self.width.margin()))
                .bg(theme::overlay())
                .on_mouse_down(MouseButton::Left, move |_, window, cx| beside(window, cx))
                .child(
                    div()
                        .id("dialog")
                        .role(gpui::Role::Dialog)
                        .occlude()
                        .track_focus(&keeps.focus)
                        .key_context("Dialog")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            let key = &event.keystroke;
                            if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
                                return;
                            }
                            if keys(event, window, cx) {
                                window.prevent_default();
                                cx.stop_propagation();
                                return;
                            }
                            match key.key.as_str() {
                                "enter" if own.is_focused(window) => enter(window, cx),
                                // Among the dialog's own fields, never to what is behind it.
                                "tab" => {
                                    let at = order.iter().position(|handle| handle.is_focused(window));
                                    if let Some(next) = next_field(order.len(), at, key.modifiers.shift) {
                                        window.focus(&order[next], cx);
                                        reveal.set(true);
                                    }
                                }
                                _ => return,
                            }
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .flex()
                        .flex_col()
                        .w(room.size.width)
                        .max_h(room.size.height)
                        .rounded_xl()
                        .border_1()
                        .border_color(theme::border_strong())
                        .bg(theme::dialog())
                        .shadow_lg()
                        .child(canvas(move |bounds, _, _| card.set(Some(bounds)), |_, _, _, _| ()).absolute().inset_0())
                        .child(head)
                        .children(body)
                        .children(self.notice.map(|notice| div().flex_none().px_5().pb_3().child(notice)))
                        .child(foot),
                ),
        )
        .with_priority(self.layer)
        .into_any_element()
    }
}

/// The field that Tab goes to, of `count` and from the one `at`.
fn next_field(count: usize, at: Option<usize>, back: bool) -> Option<usize> {
    match (count, at, back) {
        (0, _, _) => None,
        (_, None, false) => Some(0),
        (_, None, true) => Some(count - 1),
        (_, Some(at), false) => Some((at + 1) % count),
        (_, Some(at), true) => Some((at + count - 1) % count),
    }
}

/// Room over a field that comes into view, for its label, and under it.
const LABEL_ROOM: f32 = 34.;

/// How far to scroll down (less than 0: up) so that `field` is in `view`, both from top to bottom.
fn scroll_to(view: (f32, f32), field: (f32, f32), room: f32) -> f32 {
    let (top, bottom) = (field.0 - room, field.1 + room);
    if top < view.0 {
        top - view.0
    } else if bottom > view.1 {
        // Of a field higher than the view, its start.
        (bottom - view.1).min(top - view.0)
    } else {
        0.
    }
}

/// After the body is painted, and so the places of its fields are known.
fn revealer(fields: Vec<Field>, keeps: &Keeps) -> impl IntoElement {
    let (scroll, reveal, first, own) = (keeps.scroll.clone(), keeps.reveal.clone(), keeps.first.clone(), keeps.focus.clone());
    canvas(
        |_, _, _| (),
        move |view, _, window, cx| {
            if !reveal.take() {
                return;
            }
            let first = first.take();
            let Some(field) = fields.iter().find(|field| field.focus_handle(cx).is_focused(window)).and_then(|field| field.bounds(cx)) else { return };
            let ends = |b: Bounds<Pixels>| (f32::from(b.top()), f32::from(b.bottom()));
            let down = scroll_to(ends(view), ends(field), f32::from(theme::sz(LABEL_ROOM)));
            if first && down > 0. {
                window.defer(cx, move |window, cx| window.focus(&own, cx));
            } else if down != 0. {
                let offset = scroll.offset();
                scroll.set_offset(point(offset.x, (offset.y - px(down)).clamp(-scroll.max_offset().y, px(0.))));
                window.on_next_frame(|window, _| window.refresh());
            }
        },
    )
    .absolute()
    .inset_0()
}

// ----- the buttons -------------------------------------------------------------------------

/// The one filled button of a dialog, and whether Enter presses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainAction {
    /// What it does, in words.
    pub label: SharedString,
    /// Something is lost by it that does not come back.
    pub danger: bool,
    /// It can act now; if not it is drawn as such.
    pub can: bool,
    /// Enter presses it too, while no field has the keyboard.
    enter: bool,
    /// The key that presses it from a field too, to show on it.
    key: Option<SharedString>,
    /// It is at work, and cannot act until that is done.
    working: bool,
}

impl MainAction {
    pub fn new(label: impl Into<SharedString>) -> Self {
        MainAction { label: label.into(), danger: false, can: true, enter: true, key: None, working: false }
    }

    /// Red, and for a click alone.
    pub fn danger(label: impl Into<SharedString>) -> Self {
        MainAction { danger: true, enter: false, ..MainAction::new(label) }
    }

    /// For a click alone: what it allows or ends deserves one.
    pub fn by_click(self) -> Self {
        MainAction { enter: false, ..self }
    }

    pub fn when(self, can: bool) -> Self {
        MainAction { can, ..self }
    }

    /// Shows the key that presses it.
    pub fn key(self, key: impl Into<SharedString>) -> Self {
        MainAction { key: Some(key.into()), ..self }
    }

    /// At work: an arc turns on it.
    pub fn working(self, working: bool) -> Self {
        MainAction { working, ..self }
    }

    pub fn takes_enter(&self) -> bool {
        self.can && self.enter
    }

    pub fn button(&self, id: &'static str, go: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<gpui::Div> {
        let label = self.label.clone();
        match (self.can, self.danger) {
            (false, _) if self.working => ui::disabled_button(id, label).flex_row_reverse().text_color(theme::muted()).child(crate::motion::spinner("main-working", 13., theme::muted())),
            (false, _) => ui::disabled_button(id, label),
            (true, true) => ui::danger_button(id, label).on_click(go),
            (true, false) => {
                let quiet = theme::on_accent().opacity(0.75);
                let key = self.key.clone().map(|key| ui::kbd(key).bg(gpui::transparent_black()).border_color(theme::on_accent().opacity(0.3)).text_color(quiet));
                ui::primary_button(id, label).on_click(go).children(key)
            }
        }
    }
}

/// The name of a field or of a part of a dialog.
pub fn label(words: impl Into<SharedString>) -> gpui::Div {
    div().text_size(theme::sz(12.)).font_weight(FontWeight::MEDIUM).text_color(theme::muted()).child(words.into())
}

/// A part of a dialog under its [`label`].
pub fn section(words: impl Into<SharedString>) -> gpui::Div {
    div().flex().flex_col().gap(theme::sz(6.)).child(label(words))
}

/// A quiet line that explains.
pub fn hint(words: impl Into<SharedString>) -> gpui::Div {
    div().text_size(theme::sz(12.)).text_color(theme::muted()).child(words.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_is_never_larger_than_the_window_less_its_margin() {
        let window = size(px(900.), px(560.));
        let free = Size::default();
        for scale in [0.9, 1., 1.15, 1.3] {
            for width in [Width::Confirm, Width::Form, Width::Wide] {
                let room = room(window, width, scale, free);
                assert!(room.size.width <= px(852.) && room.size.height <= px(512.), "{width:?} at {scale}: {room:?}");
            }
        }
        assert_eq!(room(window, Width::Large, 1.3, free).size, size(px(868.), px(528.)));
        // Where there is room, each has its own width, and it grows with the text.
        let large = size(px(1600.), px(1000.));
        assert_eq!(room(large, Width::Confirm, 1., free).size, size(px(440.), px(760.)));
        assert_eq!(room(large, Width::Form, 1., free).size, size(px(600.), px(760.)));
        assert_eq!(room(large, Width::Wide, 1.3, free).size.width.round(), px(884.));
        // A window of no size at all is no reason to panic.
        assert_eq!(room(size(px(10.), px(10.)), Width::Form, 1., free).size, size(px(0.), px(0.)));
    }

    #[test]
    fn a_dialog_never_lies_under_the_buttons_of_the_window() {
        let window = size(px(900.), px(560.));
        for scale in [0.9, 1., 1.15, 1.3] {
            let caption = size(px(144. * scale), px(50. * scale));
            for width in [Width::Confirm, Width::Form, Width::Wide, Width::Large] {
                let room = room(window, width, scale, caption);
                let right = (window.width + room.size.width) / 2.;
                assert!(right <= window.width - caption.width || room.top >= caption.height, "{width:?} at {scale}: {room:?}");
                assert!(room.top + room.size.height <= window.height - px(16.), "{width:?} at {scale}: {room:?}");
            }
        }
        // One that hangs has its place where there is the room, and never less height for it.
        let hangs = room(size(px(1440.), px(900.)), Width::Large, 1., Size::default());
        assert_eq!((hangs.top, hangs.size.height), (px(144.), px(740.)));
        assert_eq!(room(window, Width::Large, 1., Size::default()).top, px(16.));
        // Large text takes that room: it still starts under the title bar.
        assert_eq!(room(size(px(1440.), px(900.)), Width::Large, 1.3, size(px(187.), px(65.))).top, px(69.));
        // A narrow one has the height of the window.
        assert_eq!(room(window, Width::Confirm, 1., size(px(144.), px(50.))), Room { size: size(px(440.), px(512.)), top: px(24.) });
    }

    #[test]
    fn a_field_out_of_view_is_scrolled_to_and_one_in_view_stays() {
        let view = (100., 400.);
        assert_eq!(scroll_to(view, (200., 240.), 30.), 0.);
        assert_eq!(scroll_to(view, (500., 540.), 30.), 170., "its foot and the room under it");
        assert_eq!(scroll_to(view, (60., 100.), 30.), -70., "its label over it");
        assert_eq!(scroll_to(view, (300., 900.), 30.), 170., "of a field higher than the view, its start");
    }

    #[test]
    fn tab_goes_round_the_fields() {
        assert_eq!(next_field(0, None, false), None);
        assert_eq!(next_field(3, None, false), Some(0));
        assert_eq!(next_field(3, None, true), Some(2));
        assert_eq!(next_field(3, Some(2), false), Some(0));
        assert_eq!(next_field(3, Some(0), true), Some(2));
        assert_eq!(next_field(1, Some(0), false), Some(0));
    }

    #[test]
    fn enter_never_presses_what_is_red_or_off_or_wants_a_click() {
        assert!(MainAction::new("Rename").takes_enter());
        assert!(!MainAction::new("Rename").when(false).takes_enter());
        assert!(!MainAction::danger("Remove worktree").takes_enter());
        assert!(!MainAction::new("Allow always").by_click().takes_enter());
    }
}
