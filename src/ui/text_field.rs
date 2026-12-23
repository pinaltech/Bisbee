//! HavasuUI's `TextField`, with two additions: `plain` and `track_focus`. Otherwise the same, so
//! that this file can go once HavasuUI has them.
#![expect(dead_code, reason = "not everything it can do is needed here")]

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, HitboxBehavior, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    RenderOnce, Role, ScrollEvent, SharedString, Subscription, Task, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, canvas, div, fill, point, prelude::*, px,
    size,
};
use havasu_ui::{ControlSize, Environment, Symbol, edit};
use std::{collections::VecDeque, ops::Range, rc::Rc, time::Duration};
use unicode_segmentation::UnicodeSegmentation as _;

type TextHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

const CURSOR_WIDTH: Pixels = px(1.5);
const BLINK: Duration = Duration::from_millis(530);
const BULLET: &str = "•";

/// A field for typing text, like SwiftUI's `TextField`.
///
/// It is as wide as its container. What is typed stays in the field until
/// [`on_commit`](Self::on_commit) hands it over, or arrives right away with
/// [`on_change`](Self::on_change).
#[derive(IntoElement)]
pub struct TextField {
    id: ElementId,
    title: SharedString,
    value: SharedString,
    placeholder: SharedString,
    symbol: Option<Symbol>,
    font_family: Option<SharedString>,
    size: ControlSize,
    align: TextAlign,
    is_capsule: bool,
    is_plain: bool,
    is_secure: bool,
    is_multiline: bool,
    is_focused: bool,
    focus: Option<FocusHandle>,
    disabled: bool,
    on_change: Option<TextHandler>,
    on_commit: Option<TextHandler>,
}

impl TextField {
    /// A field with this text in it. The title is what screen readers say.
    ///
    /// When `value` changes, it replaces what is in the field, unless that is being edited or the value is only
    /// a late answer to [`on_change`](Self::on_change).
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            value: value.into(),
            placeholder: SharedString::default(),
            symbol: None,
            font_family: None,
            size: ControlSize::Large,
            align: TextAlign::Left,
            is_capsule: false,
            is_plain: false,
            is_secure: false,
            is_multiline: false,
            is_focused: false,
            focus: None,
            disabled: false,
            on_change: None,
            on_commit: None,
        }
    }

    /// Sets what is shown while the field is empty.
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Puts an icon in front of the text.
    pub fn symbol(mut self, symbol: Symbol) -> Self {
        self.symbol = Some(symbol);
        self
    }

    /// Sets the font, for example to a monospaced one.
    pub fn font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// Sets how high the field is, unless it has several lines.
    pub fn control_size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// Sets the side the text is on, unless it has several lines.
    pub fn text_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Rounds the ends of the field, as is usual for searching. If it only has
    /// [`on_change`](Self::on_change), escape clears it.
    pub fn capsule(mut self) -> Self {
        self.is_capsule = true;
        self
    }

    /// Leaves out the border, the background and the space around the text, for a field on a
    /// surface of its own. Like SwiftUI's `textFieldStyle(.plain)`.
    pub fn plain(mut self) -> Self {
        self.is_plain = true;
        self
    }

    /// Hides what is typed, like SwiftUI's `SecureField`.
    pub fn secure(mut self, is_secure: bool) -> Self {
        self.is_secure = is_secure;
        self
    }

    /// Lets the text have several lines. The field is then as high as its container.
    pub fn multiline(mut self) -> Self {
        self.is_multiline = true;
        self
    }

    /// Puts the cursor in the field, and selects its text, when it appears.
    pub fn focused(mut self) -> Self {
        self.is_focused = true;
        self
    }

    /// Uses this focus handle, so that the view can move the focus to the field at any time. It
    /// has to be the same one for as long as the field is shown.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Dims the field and ignores input.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the text after every change.
    pub fn on_change(
        mut self,
        action: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(action));
        self
    }

    /// Called with the text if it is different when Return is pressed or the field is left.
    pub fn on_commit(
        mut self,
        action: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_commit = Some(Rc::new(action));
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let is_focused = self.is_focused;
        let own_focus = self.focus;
        let editor = window.with_id(self.id.clone(), |window| {
            window.use_keyed_state("editor", cx, |window, cx| {
                let editor = Editor::new(own_focus, window, cx);
                if is_focused {
                    editor.focus.focus(window, cx);
                }
                editor
            })
        });
        let focus = editor.update(cx, |editor, _| {
            editor.is_secure = self.is_secure;
            editor.is_multiline = self.is_multiline;
            editor.is_capsule = self.is_capsule;
            editor.align = if self.is_multiline {
                TextAlign::Left
            } else {
                self.align
            };
            editor.on_change = self.on_change;
            editor.on_commit = self.on_commit;
            editor.set_value(self.value);
            if is_focused && !std::mem::replace(&mut editor.was_focused_once, true) {
                editor.selection = 0..editor.text.len();
            }
            editor.focus.clone()
        });
        let has_focus = focus.is_focused(window) && !self.disabled;
        let radius = if self.is_capsule { px(999.) } else { px(7.) };
        let font_size = self.size.font_size();
        let is_empty = editor.read(cx).text.is_empty();
        let shown_value = if self.is_secure {
            SharedString::default()
        } else {
            editor.read(cx).text.clone().into()
        };
        let accent = environment.accent;
        let label = environment.label();

        div()
            .id(self.id)
            .role(match (self.is_secure, self.is_multiline) {
                (true, _) => Role::PasswordInput,
                (_, true) => Role::MultilineTextInput,
                _ => Role::TextInput,
            })
            .aria_label(self.title)
            .aria_value(shown_value)
            .relative()
            .flex()
            .w_full()
            .min_w_0()
            .map(|field| {
                if self.is_plain {
                    field
                        .gap(px(6.))
                        .when(self.is_multiline, |field| field.h_full())
                        .when(!self.is_multiline, |field| {
                            field.items_center().h(self.size.height())
                        })
                } else if self.is_multiline {
                    field.h_full().py(px(8.)).px(px(10.))
                } else {
                    let padding = if self.is_capsule { 10. } else { 8. };
                    field
                        .items_center()
                        .h(self.size.height())
                        .px(px(padding))
                        .gap(px(6.))
                }
            })
            .when(!self.is_plain, |field| {
                field
                    .rounded(radius)
                    .border_1()
                    .border_color(if has_focus {
                        accent.opacity(0.85)
                    } else {
                        label.opacity(if environment.dark { 0.09 } else { 0.14 })
                    })
                    .bg(if environment.dark {
                        gpui::black().opacity(0.22)
                    } else {
                        gpui::white().opacity(0.6)
                    })
            })
            .text_size(font_size)
            .line_height(font_size * 1.35)
            .text_color(label)
            .when(self.disabled, |field| field.opacity(0.45))
            .when_some(self.font_family, |field, family| field.font_family(family))
            .children(self.symbol.map(|symbol| {
                symbol
                    .view()
                    .point_size(font_size)
                    .color(environment.secondary_label())
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .map(|area| {
                        if self.is_multiline {
                            area.h_full()
                        } else {
                            area.h(font_size * 1.35)
                        }
                    })
                    .when(is_empty, |area| {
                        area.child(
                            div()
                                .absolute()
                                .inset_0()
                                .truncate()
                                .text_align(self.align)
                                .text_color(label.opacity(0.35))
                                .child(self.placeholder),
                        )
                    })
                    .child(text_area(editor.clone(), !self.disabled, accent, label)),
            )
            .when(!self.disabled, |field| {
                field
                    .track_focus(&focus.tab_stop(true))
                    .key_context("TextField")
                    .cursor(CursorStyle::IBeam)
                    .map(|field| listen_to_edits(field, &editor))
                    .on_key_down(move |event, window, cx| {
                        editor.update(cx, |editor, cx| editor.key_down(event, window, cx));
                    })
            })
    }
}

/// Makes the items of an Edit menu work.
fn listen_to_edits<E: InteractiveElement>(field: E, editor: &Entity<Editor>) -> E {
    fn listener<A>(
        editor: &Entity<Editor>,
        edit: fn(&mut Editor, &mut Window, &mut Context<Editor>),
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        let editor = editor.clone();
        move |_, window, cx| editor.update(cx, |editor, cx| edit(editor, window, cx))
    }
    field
        .on_action(listener::<edit::Undo>(editor, |editor, window, cx| {
            editor.travel(false, window, cx);
        }))
        .on_action(listener::<edit::Redo>(editor, |editor, window, cx| {
            editor.travel(true, window, cx);
        }))
        .on_action(listener::<edit::Cut>(editor, Editor::cut))
        .on_action(listener::<edit::Copy>(editor, |editor, _, cx| {
            editor.copy(cx);
        }))
        .on_action(listener::<edit::Paste>(editor, Editor::paste))
        .on_action(listener::<edit::SelectAll>(editor, |editor, _, cx| {
            editor.select(0..editor.text.len(), cx);
        }))
}

/// Lays out, paints and edits the text itself.
fn text_area(
    editor: Entity<Editor>,
    is_enabled: bool,
    accent: gpui::Hsla,
    color: gpui::Hsla,
) -> impl IntoElement {
    let layout_editor = editor.clone();
    canvas(
        move |bounds, window, cx| {
            layout_editor.update(cx, |editor, _| editor.layout(bounds, color, window));
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, cx| {
            let focus = editor.read(cx).focus.clone();
            if is_enabled {
                window.handle_input(&focus, ElementInputHandler::new(bounds, editor.clone()), cx);
                listen_to_mouse(&editor, hitbox, window);
            }
            let has_focus = is_enabled && focus.is_focused(window) && window.is_window_active();
            // The cursor may stand right at the edge.
            let mask = Bounds::new(
                bounds.origin - point(px(1.), px(1.)),
                bounds.size + size(px(2.), px(2.)),
            );
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                let editor = editor.read(cx);
                let (selection, cursor) = (editor.selection_bounds(), editor.cursor_bounds());
                let (lines, line_height) = (editor.lines.clone(), editor.line_height);
                let origin = editor.origin();
                let is_blank = editor.is_blank;
                if has_focus {
                    for bounds in selection {
                        window.paint_quad(fill(bounds, accent.opacity(0.35)));
                    }
                }
                for line in lines.iter() {
                    let origin = origin + point(px(0.), line.top);
                    _ = line
                        .shaped
                        .paint(origin, line_height, TextAlign::Left, None, window, cx);
                }
                if has_focus
                    && !is_blank
                    && let Some(cursor) = cursor
                {
                    window.paint_quad(fill(cursor, accent).corner_radii(CURSOR_WIDTH / 2.));
                }
            });
        },
    )
    .size_full()
}

fn listen_to_mouse(editor: &Entity<Editor>, hitbox: gpui::Hitbox, window: &mut Window) {
    window.on_mouse_event({
        let (editor, hitbox) = (editor.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                editor.update(cx, |editor, cx| {
                    let offset = editor.offset_at(event.position);
                    match event.click_count {
                        1 => editor.move_to(offset, event.modifiers.shift, cx),
                        2 => editor.select(editor.word_at(offset), cx),
                        _ => editor.select(0..editor.text.len(), cx),
                    }
                    editor.is_dragging = event.click_count == 1;
                });
            }
        }
    });
    window.on_mouse_event({
        let editor = editor.clone();
        move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || !editor.read(cx).is_dragging {
                return;
            }
            editor.update(cx, |editor, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    let offset = editor.offset_at(event.position);
                    editor.move_to(offset, true, cx);
                } else {
                    editor.is_dragging = false;
                }
            });
        }
    });
    window.on_mouse_event({
        let editor = editor.clone();
        move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && editor.read(cx).is_dragging {
                editor.update(cx, |editor, _| editor.is_dragging = false);
            }
        }
    });
    window.on_mouse_event({
        let editor = editor.clone();
        move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                editor.update(cx, |editor, cx| {
                    let delta = event.delta.pixel_delta(editor.line_height);
                    if editor.scroll_by(delta.y) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                });
            }
        }
    });
}

#[derive(Clone, PartialEq)]
struct Snapshot {
    text: String,
    selection: Range<usize>,
}

/// A line that was typed, which may be wrapped into several.
struct Line {
    /// Where it starts in the shown text.
    start: usize,
    top: Pixels,
    shaped: WrappedLine,
}

/// How many changes can be waiting for an answer.
const MAX_REPORTED: usize = 64;

/// The state of a field. Offsets are in bytes of `text`, and always between two graphemes.
struct Editor {
    focus: FocusHandle,
    /// What the field was last told to show.
    value: SharedString,
    /// What was last handed over with `on_commit`, or `value` if that is newer.
    committed: SharedString,
    /// What was handed over with `on_change` and may still come back as `value`.
    reported: VecDeque<SharedString>,
    text: String,
    selection: Range<usize>,
    /// Whether the cursor is at the start of the selection.
    is_reversed: bool,
    /// Text that an input method is still composing.
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Whether the next typed character belongs to the same step of undo.
    is_typing: bool,

    is_secure: bool,
    is_multiline: bool,
    is_capsule: bool,
    was_focused_once: bool,
    align: TextAlign,
    on_change: Option<TextHandler>,
    on_commit: Option<TextHandler>,

    lines: Rc<Vec<Line>>,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
    scroll: Point<Pixels>,
    /// Whether the next layout should scroll to the cursor.
    reveals_cursor: bool,
    is_dragging: bool,

    is_blank: bool,
    blink: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl Editor {
    fn new(focus: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = focus.unwrap_or_else(|| cx.focus_handle());
        let subscriptions = [
            cx.on_focus(&focus, window, |this, _, cx| this.start_blinking(cx)),
            cx.on_blur(&focus, window, |this, window, cx| {
                this.blink = None;
                this.marked = None;
                this.is_typing = false;
                this.commit(window, cx);
                cx.notify();
            }),
        ];
        Self {
            focus,
            value: SharedString::default(),
            committed: SharedString::default(),
            reported: VecDeque::new(),
            text: String::new(),
            selection: 0..0,
            is_reversed: false,
            marked: None,
            undo: Vec::new(),
            redo: Vec::new(),
            is_typing: false,
            is_secure: false,
            is_multiline: false,
            is_capsule: false,
            was_focused_once: false,
            align: TextAlign::Left,
            on_change: None,
            on_commit: None,
            lines: Rc::default(),
            line_height: px(16.),
            bounds: Bounds::default(),
            scroll: Point::default(),
            reveals_cursor: false,
            is_dragging: false,
            is_blank: false,
            blink: None,
            _subscriptions: subscriptions,
        }
    }

    fn set_value(&mut self, value: SharedString) {
        if value == self.value {
            return;
        }
        // An answer to an earlier letter must not replace the ones typed since.
        if let Some(index) = self.reported.iter().position(|text| *text == value) {
            self.reported.drain(..=index);
            self.value = value.clone();
            if self.on_commit.is_none() {
                self.committed = value;
            }
            return;
        }
        // Nor must any other value while the text is being edited.
        let is_edited = self.text != *self.committed;
        self.value = value.clone();
        if !is_edited || self.on_commit.is_none() {
            self.committed = value.clone();
            if self.text != *value {
                self.text = value.to_string();
                self.selection = self.text.len()..self.text.len();
                self.scroll = Point::default();
                self.undo.clear();
                self.redo.clear();
                self.reported.clear();
            }
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text == *self.committed {
            return;
        }
        self.committed = self.text.clone().into();
        if let Some(on_commit) = self.on_commit.clone() {
            let text = self.committed.clone();
            window.defer(cx, move |window, cx| on_commit(&text, window, cx));
        }
    }

    fn start_blinking(&mut self, cx: &mut Context<Self>) {
        self.is_blank = false;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let result = this.update(cx, |this, cx| {
                    this.is_blank = !this.is_blank;
                    cx.notify();
                });
                if result.is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    // Moving the cursor.

    fn cursor(&self) -> usize {
        if self.is_reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }

    fn select(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.selection = range;
        self.is_reversed = false;
        self.moved(cx);
    }

    fn move_to(&mut self, offset: usize, extends_selection: bool, cx: &mut Context<Self>) {
        if extends_selection {
            let anchor = if self.is_reversed {
                self.selection.end
            } else {
                self.selection.start
            };
            self.is_reversed = offset < anchor;
            self.selection = offset.min(anchor)..offset.max(anchor);
        } else {
            self.selection = offset..offset;
            self.is_reversed = false;
        }
        self.moved(cx);
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.is_typing = false;
        self.reveals_cursor = true;
        self.start_blinking(cx);
    }

    fn previous(&self, offset: usize, unit: Unit) -> usize {
        let before = &self.text[..offset];
        match unit {
            Unit::Grapheme => before
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(index, _)| index),
            // The words of a password are nobody's business.
            Unit::Word if self.is_secure => 0,
            Unit::Word => before
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(index, _)| index),
            Unit::Line => before.rfind('\n').map_or(0, |index| index + 1),
        }
    }

    fn next(&self, offset: usize, unit: Unit) -> usize {
        let after = &self.text[offset..];
        let length = match unit {
            Unit::Grapheme => after.graphemes(true).next().map_or(0, str::len),
            Unit::Word if self.is_secure => after.len(),
            Unit::Word => after
                .unicode_word_indices()
                .next()
                .map_or(after.len(), |(index, word)| index + word.len()),
            Unit::Line => after.find('\n').unwrap_or(after.len()),
        };
        offset + length
    }

    fn word_at(&self, offset: usize) -> Range<usize> {
        if self.is_secure {
            return 0..self.text.len();
        }
        self.text
            .split_word_bound_indices()
            .map(|(index, word)| index..index + word.len())
            .find(|range| range.contains(&offset))
            .unwrap_or_else(|| self.previous(self.text.len(), Unit::Word)..self.text.len())
    }

    /// The offset one line further up or down.
    fn vertical(&self, distance: f32) -> usize {
        let cursor = self.position(self.shown_offset(self.cursor()));
        let y = cursor.y + self.line_height * (distance + 0.5);
        if y < px(0.) {
            0
        } else if y >= self.height() {
            self.text.len()
        } else {
            self.offset_at(self.origin() + point(cursor.x, y))
        }
    }

    // Changing the text.

    fn remember(&mut self, is_typing: bool) {
        if !(is_typing && self.is_typing) {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                selection: self.selection.clone(),
            });
        }
        self.redo.clear();
        self.is_typing = is_typing;
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> usize {
        let cleaned;
        let text = if self.is_multiline {
            cleaned = text.replace("\r\n", "\n").replace('\r', "\n");
            &cleaned
        } else {
            cleaned = text.replace(['\n', '\r'], " ");
            &cleaned
        };
        self.text.replace_range(range.clone(), text);
        range.start + text.len()
    }

    fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let is_typing = self.selection.is_empty() && text.graphemes(true).count() == 1;
        self.remember(is_typing);
        let end = self.replace(self.selection.clone(), text);
        self.changed(end, window, cx);
    }

    fn delete(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let range = if self.selection.is_empty() {
            self.cursor().min(to)..self.cursor().max(to)
        } else {
            self.selection.clone()
        };
        if range.is_empty() {
            return;
        }
        self.remember(false);
        let end = self.replace(range, "");
        self.changed(end, window, cx);
    }

    /// Follows every change of the text, which leaves the cursor at `cursor`.
    fn changed(&mut self, cursor: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = cursor..cursor;
        self.is_reversed = false;
        self.report_change(window, cx);
    }

    fn report_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveals_cursor = true;
        self.start_blinking(cx);
        if let Some(on_change) = self.on_change.clone() {
            let text = SharedString::from(self.text.clone());
            if self.reported.len() == MAX_REPORTED {
                self.reported.pop_front();
            }
            self.reported.push_back(text.clone());
            window.defer(cx, move |window, cx| on_change(&text, window, cx));
        }
    }

    fn travel(&mut self, is_redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (from, to) = if is_redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(snapshot) = from.pop() else { return };
        to.push(Snapshot {
            text: std::mem::replace(&mut self.text, snapshot.text),
            selection: std::mem::replace(&mut self.selection, snapshot.selection),
        });
        self.is_typing = false;
        self.is_reversed = false;
        self.report_change(window, cx);
    }

    fn copy(&self, cx: &mut App) -> bool {
        let is_possible = !self.is_secure && !self.selection.is_empty();
        if is_possible {
            let text = self.text[self.selection.clone()].to_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        is_possible
    }

    fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy(cx) {
            self.delete(self.cursor(), window, cx);
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert(&text, window, cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Input methods use the same keys to choose what they insert.
        if self.marked.is_some() {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let is_mac = cfg!(target_os = "macos");
        let command = modifiers.secondary(cx);
        let shift = modifiers.shift;
        let by_word = if is_mac {
            modifiers.alt
        } else {
            modifiers.control
        };
        let unit = match (is_mac && modifiers.platform, by_word) {
            (true, _) => Unit::Line,
            (_, true) => Unit::Word,
            _ => Unit::Grapheme,
        };
        let cursor = self.cursor();
        let has_selection = !self.selection.is_empty();
        match event.keystroke.key.as_str() {
            "left" if has_selection && !shift && unit == Unit::Grapheme => {
                self.move_to(self.selection.start, false, cx);
            }
            "right" if has_selection && !shift && unit == Unit::Grapheme => {
                self.move_to(self.selection.end, false, cx);
            }
            "left" => self.move_to(self.previous(cursor, unit), shift, cx),
            "right" => self.move_to(self.next(cursor, unit), shift, cx),
            "up" if !self.is_multiline || unit == Unit::Line => self.move_to(0, shift, cx),
            "down" if !self.is_multiline || unit == Unit::Line => {
                self.move_to(self.text.len(), shift, cx);
            }
            "up" => self.move_to(self.vertical(-1.), shift, cx),
            "down" => self.move_to(self.vertical(1.), shift, cx),
            "home" => self.move_to(self.previous(cursor, Unit::Line), shift, cx),
            "end" => self.move_to(self.next(cursor, Unit::Line), shift, cx),
            "a" if is_mac && modifiers.control => {
                self.move_to(self.previous(cursor, Unit::Line), shift, cx);
            }
            "e" if is_mac && modifiers.control => {
                self.move_to(self.next(cursor, Unit::Line), shift, cx);
            }
            "backspace" => self.delete(self.previous(cursor, unit), window, cx),
            "delete" => self.delete(self.next(cursor, unit), window, cx),
            "a" if command => self.select(0..self.text.len(), cx),
            "c" if command => _ = self.copy(cx),
            "x" if command => self.cut(window, cx),
            "v" if command => self.paste(window, cx),
            "z" if command => self.travel(shift, window, cx),
            "y" if command && !is_mac => self.travel(true, window, cx),
            "enter" if self.is_multiline && !command => self.insert("\n", window, cx),
            "enter" => self.commit(window, cx),
            "tab" if shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            // If there is nothing to take back, whatever is around the field may have a use for it.
            "escape" if self.on_commit.is_some() && self.text != *self.committed => {
                self.remember(false);
                self.text = self.committed.to_string();
                self.changed(self.text.len(), window, cx);
            }
            "escape" if self.on_commit.is_none() && self.is_capsule && !self.text.is_empty() => {
                self.remember(false);
                self.text.clear();
                self.changed(0, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // What is shown can be different from the text, if that is secret.

    fn shown_text(&self) -> SharedString {
        if self.is_secure {
            BULLET.repeat(self.text.graphemes(true).count()).into()
        } else {
            self.text.clone().into()
        }
    }

    fn shown_offset(&self, offset: usize) -> usize {
        if self.is_secure {
            self.text[..offset].graphemes(true).count() * BULLET.len()
        } else {
            offset
        }
    }

    fn offset_of_shown(&self, shown: usize) -> usize {
        if self.is_secure {
            self.text
                .grapheme_indices(true)
                .nth(shown / BULLET.len())
                .map_or(self.text.len(), |(index, _)| index)
        } else {
            // A glyph can stand for a part of a grapheme.
            self.text
                .grapheme_indices(true)
                .map(|(index, _)| index)
                .take_while(|index| *index <= shown)
                .last()
                .filter(|_| shown < self.text.len())
                .unwrap_or(self.text.len())
        }
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, color: gpui::Hsla, window: &mut Window) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        self.line_height = window.line_height();
        self.bounds = bounds;
        let text = self.shown_text();
        let run = |len| TextRun {
            color,
            ..style.to_run(len)
        };
        let runs = match &self.marked {
            Some(marked) if !self.is_secure => vec![
                run(marked.start),
                TextRun {
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color),
                        wavy: false,
                    }),
                    ..run(marked.len())
                },
                run(text.len() - marked.end),
            ],
            _ => vec![run(text.len())],
        };
        let wrap_width = self.is_multiline.then_some(bounds.size.width);
        let shaped = window
            .text_system()
            .shape_text(text, font_size, &runs, wrap_width, None)
            .unwrap_or_default();
        let (mut start, mut top) = (0, px(0.));
        let lines = shaped
            .into_iter()
            .map(|shaped| {
                let line = Line { start, top, shaped };
                start += line.shaped.len() + 1;
                top += line.shaped.size(self.line_height).height;
                line
            })
            .collect();
        self.lines = Rc::new(lines);

        let cursor = self.position(self.shown_offset(self.cursor()));
        if std::mem::take(&mut self.reveals_cursor) {
            let reveal = |scroll: Pixels, start: Pixels, end: Pixels, room: Pixels| {
                scroll.min(start).max(end - room)
            };
            self.scroll.x = reveal(
                self.scroll.x,
                cursor.x,
                cursor.x + CURSOR_WIDTH,
                bounds.size.width,
            );
            self.scroll.y = reveal(
                self.scroll.y,
                cursor.y,
                cursor.y + self.line_height,
                bounds.size.height,
            );
        }
        let room = |content: Pixels, room: Pixels| (content - room).max(px(0.));
        self.scroll.x = self.scroll.x.clamp(
            px(0.),
            if self.is_multiline {
                px(0.)
            } else {
                room(self.width() + CURSOR_WIDTH, bounds.size.width)
            },
        );
        self.scroll.y = self
            .scroll
            .y
            .clamp(px(0.), room(self.height(), bounds.size.height));
    }

    fn scroll_by(&mut self, delta: Pixels) -> bool {
        let room = (self.height() - self.bounds.size.height).max(px(0.));
        let scroll = (self.scroll.y - delta).clamp(px(0.), room);
        let has_moved = scroll != self.scroll.y;
        self.scroll.y = scroll;
        has_moved
    }

    fn width(&self) -> Pixels {
        self.lines
            .iter()
            .map(|line| line.shaped.width())
            .fold(px(0.), Pixels::max)
    }

    fn height(&self) -> Pixels {
        self.lines.last().map_or(self.line_height, |line| {
            line.top + line.shaped.size(self.line_height).height
        })
    }

    /// Where the text starts in the window.
    fn origin(&self) -> Point<Pixels> {
        let room = (self.bounds.size.width - self.width() - CURSOR_WIDTH).max(px(0.));
        let indent = match self.align {
            TextAlign::Left => px(0.),
            TextAlign::Center => room / 2.,
            TextAlign::Right => room,
        };
        self.bounds.origin - self.scroll + point(indent, px(0.))
    }

    /// Where an offset of the shown text is, seen from its start.
    fn position(&self, shown: usize) -> Point<Pixels> {
        let Some(line) = self.lines.iter().rev().find(|line| line.start <= shown) else {
            return Point::default();
        };
        let position = line
            .shaped
            .position_for_index(shown - line.start, self.line_height)
            .unwrap_or_default();
        position + point(px(0.), line.top)
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let position = position - self.origin();
        if !self.is_multiline {
            return self.lines.first().map_or(0, |line| {
                let index = line
                    .shaped
                    .closest_index_for_position(point(position.x, px(0.)), self.line_height);
                self.offset_of_shown(index.unwrap_or_else(|index| index))
            });
        }
        if position.y < px(0.) {
            return 0;
        }
        if position.y >= self.height() {
            return self.text.len();
        }
        let Some(line) = self.lines.iter().rev().find(|line| line.top <= position.y) else {
            return 0;
        };
        let index = line
            .shaped
            .closest_index_for_position(position - point(px(0.), line.top), self.line_height);
        self.offset_of_shown(line.start + index.unwrap_or_else(|index| index))
    }

    fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        self.selection.is_empty().then(|| {
            let position = self.origin() + self.position(self.shown_offset(self.cursor()));
            Bounds::new(position, size(CURSOR_WIDTH, self.line_height))
        })
    }

    fn selection_bounds(&self) -> Vec<Bounds<Pixels>> {
        self.range_bounds(&self.selection)
    }

    /// One rectangle for every line that the range is in.
    fn range_bounds(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        if range.is_empty() {
            return Vec::new();
        }
        let start = self.position(self.shown_offset(range.start));
        let end = self.position(self.shown_offset(range.end));
        let origin = self.origin();
        let width = self.bounds.size.width.max(self.width());
        let mut rows = Vec::new();
        let mut y = start.y;
        while y <= end.y + px(0.5) {
            let left = if y == start.y { start.x } else { px(0.) };
            let right = if (y - end.y).abs() < px(0.5) {
                end.x
            } else {
                width
            };
            rows.push(Bounds::new(
                origin + point(left, y),
                size(right - left, self.line_height),
            ));
            y += self.line_height;
        }
        rows
    }

    // Input methods count in UTF-16.

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let offset = |target: usize| {
            let mut count = 0;
            self.text
                .char_indices()
                .find(|(_, char)| {
                    let is_there = count >= target;
                    count += char.len_utf16();
                    is_there
                })
                .map_or(self.text.len(), |(index, _)| index)
        };
        let start = offset(range.start);
        start..offset(range.end).max(start)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let count = |offset: usize| self.text[..offset].encode_utf16().count();
        count(range.start)..count(range.end)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Grapheme,
    Word,
    Line,
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        *adjusted_range = Some(self.range_to_utf16(&range));
        // Other programs may ask, too.
        (!self.is_secure).then(|| self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selection),
            reversed: self.is_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.range_from_utf16(&range));
        if let Some(range) = range.or(self.marked.take()) {
            self.marked = None;
            self.selection = range;
        }
        self.insert(text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked.is_none() {
            self.remember(false);
        }
        let range = range
            .map(|range| self.range_from_utf16(&range))
            .or(self.marked.take())
            .unwrap_or_else(|| self.selection.clone());
        let start = range.start;
        let end = self.replace(range, text);
        self.marked = (end > start).then_some(start..end);
        self.changed(end, window, cx);
        if let Some(selected) = selected {
            let before = self.range_to_utf16(&(start..start)).start;
            self.selection =
                self.range_from_utf16(&(before + selected.start..before + selected.end));
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range);
        let position = self.origin() + self.position(self.shown_offset(range.start));
        Some(
            self.range_bounds(&range)
                .first()
                .copied()
                .unwrap_or(Bounds::new(position, size(px(0.), self.line_height))),
        )
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_at(position);
        Some(self.range_to_utf16(&(offset..offset)).start)
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(self.range_from_utf16(&range), cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }
}
