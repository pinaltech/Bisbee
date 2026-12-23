//! Small elements that several views share.

use super::theme;
use havasu_ui::{Glass, gpui::*, prelude::*};
use std::{rc::Rc, time::Duration};

/// A borderless button with an icon, for places that are on glass already.
pub fn icon_button(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    symbol: Symbol,
    size: f32,
) -> Button {
    Button::icon(id, title, symbol)
        .button_style(ButtonStyle::Custom(Glass::identity()))
        .interaction(Interaction::Press)
        .border_shape(ButtonBorderShape::Circle)
        .frame(px(size), px(size))
        .symbol_font(px(size * 0.55), FontWeight::NORMAL)
}

/// A button without glass, for what only shows while the pointer is over something. Glass takes the
/// pointer for itself, which would make it leave that something, and so hide the button.
pub fn quiet_button(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    symbol: Symbol,
    color: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(accesskit::Role::Button)
        .aria_label(title.into())
        .flex()
        .flex_none()
        .size(px(26.))
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(move |button| button.bg(color.opacity(0.16)))
        .active(move |button| button.bg(color.opacity(0.3)))
        .child(symbol.view().point_size(px(14.5)).color(color))
}

/// Glass that hangs somewhere above everything else, until there is a click beside it.
pub fn popover(
    id: &'static str,
    position: Point<Pixels>,
    anchor: Anchor,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let size = window.viewport_size();
    let environment = Environment::of(window, cx);
    let tint = if environment.dark {
        hsla(0.67, 0.08, 0.13, 0.82)
    } else {
        gpui::white().opacity(0.82)
    };
    let dismiss = Rc::new(on_dismiss);
    let other = dismiss.clone();
    div()
        .absolute()
        .inset_0()
        .child(
            deferred(
                anchored().position(Point::default()).child(
                    div()
                        .id((id, 0usize))
                        .occlude()
                        .w(size.width)
                        .h(size.height)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| dismiss(window, cx))
                        .on_mouse_down(MouseButton::Right, move |_, window, cx| other(window, cx)),
                ),
            )
            .with_priority(1),
        )
        .child(
            deferred(
                anchored()
                    .position(position)
                    .anchor(anchor)
                    .snap_to_window_with_margin(px(10.))
                    .child(
                        div()
                            .id(id)
                            .occlude()
                            .text_color(environment.label())
                            .child(content)
                            .glass_effect(
                                (id, 1usize),
                                Glass::regular().tint(tint),
                                GlassShape::RoundedRectangle(px(20.)),
                            ),
                    ),
            )
            .with_priority(2),
        )
        .into_any_element()
}

/// A sheet of glass in the middle of the window, which dims everything else.
pub fn sheet(
    id: &'static str,
    width: f32,
    content: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let environment = Environment::of(window, cx);
    let tint = if environment.dark {
        hsla(0.67, 0.08, 0.13, 0.9)
    } else {
        gpui::white().opacity(0.9)
    };
    let height = window.viewport_size().height - px(48.);
    div()
        .id((id, 0usize))
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::black().opacity(if environment.dark { 0.38 } else { 0.18 }))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            on_dismiss(window, cx);
        })
        .child(
            div()
                .id(id)
                .occlude()
                .w(px(width))
                .max_h(height)
                .overflow_hidden()
                .flex()
                .flex_col()
                .text_color(environment.label())
                .text_size(px(13.))
                .child(content)
                .glass_effect(
                    (id, 1usize),
                    Glass::regular().tint(tint),
                    GlassShape::RoundedRectangle(px(26.)),
                ),
        )
        .with_animation(
            (id, 2usize),
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
            |sheet, progress| sheet.opacity(progress),
        )
        .into_any_element()
}

/// The top of a sheet.
pub fn sheet_title(title: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(17.))
        .font_weight(FontWeight::BOLD)
        .child(title.into())
}

/// Text beside a control, or anything else in a row of a form.
pub fn form_row(title: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .min_h(px(38.))
        .child(title.into())
        .child(control)
}

/// Rows that belong together, on a surface of their own.
pub fn group(environment: &Environment) -> Div {
    div()
        .flex()
        .flex_col()
        .px(px(14.))
        .py(px(4.))
        .rounded(px(14.))
        .bg(environment.label().opacity(0.05))
        .border_1()
        .border_color(theme::hairline(environment))
}

/// Three dots that take turns, while someone is typing or something is loading.
pub fn dots(id: impl Into<ElementId>, color: Hsla) -> impl IntoElement {
    let id = id.into();
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .children((0..3).map(move |index| {
            div().size(px(6.)).rounded_full().bg(color).with_animation(
                ElementId::NamedChild(std::sync::Arc::new(id.clone()), index.to_string().into()),
                // More than this would keep the computer busy for nothing.
                Animation::new(Duration::from_millis(1200))
                    .repeat()
                    .with_max_fps(20.),
                move |dot, time| {
                    let phase = (time - index as f32 * 0.16).rem_euclid(1.);
                    let lift = (phase * std::f32::consts::TAU).sin().max(0.);
                    dot.opacity(0.35 + 0.65 * lift)
                },
            )
        }))
}

/// Calls `action` when Return is pressed in a field inside `form`, instead of the field.
pub fn on_return<E: InteractiveElement>(
    form: E,
    action: impl Fn(&mut Window, &mut App) + 'static,
) -> E {
    form.capture_key_down(move |event, window, cx| {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "enter" && !modifiers.shift && !modifiers.alt {
            cx.stop_propagation();
            action(window, cx);
        }
    })
}

/// What appears next to the pointer after a while.
pub struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        div().pt(px(6.)).child(
            div()
                .px(px(9.))
                .py(px(4.))
                .max_w(px(260.))
                .rounded(px(8.))
                .shadow_md()
                .border_1()
                .border_color(theme::hairline(&environment))
                .bg(theme::background(&environment))
                .text_color(environment.label())
                .text_size(px(11.))
                .child(self.0.clone()),
        )
    }
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}
