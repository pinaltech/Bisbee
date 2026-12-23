//! How a single message looks.

use super::{
    conversation::{Conversation, ConversationEvent},
    pictures::{avatar, has_failed, picture},
    theme,
    widgets::{dots, icon_button, quiet_button, tip},
};
use crate::matrix::{
    rich::{Block, BlockKind, Rich, Style},
    timeline::{Body, Delivery, Entry, EntryKind, FileKind, Media, Message},
};
use havasu_ui::{gpui::*, prelude::*};
use std::sync::Arc;

/// How close messages have to be to look like one, in milliseconds.
const TOGETHER: i64 = 5 * 60 * 1000;
const PICTURE: (f32, f32) = (360., 340.);
const AVATAR: f32 = 30.;

/// The colors of what is in a bubble.
#[derive(Clone, Copy)]
struct Ink {
    text: Hsla,
    faint: Hsla,
    link: Hsla,
    fill: Hsla,
}

/// Where a message is in a row of messages of the same person.
#[derive(Clone, Copy, PartialEq)]
pub struct Position {
    pub is_first: bool,
    pub is_last: bool,
}

fn follows(earlier: &Entry, later: &Entry) -> bool {
    match (&earlier.kind, &later.kind) {
        (EntryKind::Message(earlier), EntryKind::Message(later)) => {
            let gap = i64::from(later.time.get()) - i64::from(earlier.time.get());
            earlier.sender.id == later.sender.id && gap.abs() < TOGETHER
        }
        _ => false,
    }
}

pub fn position(entries: &[Arc<Entry>], index: usize) -> Position {
    let visible = |entry: &&Arc<Entry>| !matches!(entry.kind, EntryKind::Hidden);
    let entry = &entries[index];
    let before = entries[..index].iter().rev().find(visible);
    let after = entries[index + 1..].iter().find(visible);
    Position {
        is_first: !before.is_some_and(|before| follows(before, entry)),
        is_last: !after.is_some_and(|after| follows(entry, after)),
    }
}

/// The text of a message, with its formatting.
fn rich_text(id: &str, rich: &Rich, ink: Ink, size: f32) -> Div {
    let count = rich.blocks.len();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(4.))
        .text_size(px(size))
        .line_height(px(size * 1.38))
        .text_color(ink.text)
        .children(rich.blocks.iter().enumerate().map(|(index, block)| {
            let id = SharedString::from(format!("{id}-{index}"));
            block_view(id, block, ink, size).when(index + 1 < count, |block| block.pb(px(1.)))
        }))
}

fn highlight(style: Style, ink: Ink) -> HighlightStyle {
    HighlightStyle {
        color: (style.link || style.mention).then_some(ink.link),
        font_weight: if style.mention {
            Some(FontWeight::SEMIBOLD)
        } else {
            style.bold.then_some(FontWeight::BOLD)
        },
        font_style: style.italic.then_some(FontStyle::Italic),
        background_color: style.code.then_some(ink.fill),
        underline: (style.underline || (style.link && !style.mention)).then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(ink.link.opacity(0.5)),
            wavy: false,
        }),
        strikethrough: style.strikethrough.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        }),
        fade_out: None,
    }
}

fn block_view(id: SharedString, block: &Block, ink: Ink, size: f32) -> Div {
    let text = StyledText::new(block.text.clone())
        .with_highlights(
            block
                .styles
                .iter()
                .map(|(range, style)| (range.clone(), highlight(*style, ink))),
        )
        .with_font_family_overrides(
            block
                .styles
                .iter()
                .filter(|(_, style)| style.code)
                .map(|(range, _)| (range.clone(), theme::MONOSPACE.into())),
        );
    let text = if block.links.is_empty() {
        text.into_any_element()
    } else {
        let (ranges, addresses): (Vec<_>, Vec<_>) = block.links.iter().cloned().unzip();
        InteractiveText::new(id.clone(), text)
            .on_click(ranges, move |index, _, cx| open_link(&addresses[index], cx))
            .into_any_element()
    };
    match &block.kind {
        BlockKind::Paragraph => div().child(text),
        BlockKind::Heading => div()
            .text_size(px(size * 1.2))
            .line_height(px(size * 1.5))
            .font_weight(FontWeight::BOLD)
            .child(text),
        BlockKind::Item(marker, depth) => div()
            .flex()
            .gap(px(6.))
            .pl(px(*depth as f32 * 16.))
            .child(
                div()
                    .flex_none()
                    .min_w(px(12.))
                    .text_color(ink.faint)
                    .child(marker.clone()),
            )
            .child(div().min_w_0().child(text)),
        BlockKind::Quote => div()
            .pl(px(9.))
            .border_l_2()
            .border_color(ink.faint.opacity(0.5))
            .text_color(ink.faint)
            .child(text),
        BlockKind::Code => div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(ink.fill)
            .font_family(theme::MONOSPACE)
            .text_size(px(size * 0.9))
            .line_height(px(size * 1.35))
            .child(text),
    }
}

/// Opens an address in the browser. Others may have written it, so it can't be just anything.
fn open_link(address: &str, cx: &mut App) {
    let is_safe = ["https://", "http://", "mailto:", "matrix:"]
        .iter()
        .any(|scheme| address.to_ascii_lowercase().starts_with(scheme));
    if is_safe {
        cx.open_url(address);
    }
}

fn picture_size(size: Option<(u32, u32)>) -> Size<Pixels> {
    let (width, height) = size.map_or((280., 210.), |(width, height)| {
        (width as f32, height as f32)
    });
    let scale = (PICTURE.0 / width).min(PICTURE.1 / height).min(1.);
    // Tiny or very narrow ones still have to be clickable.
    gpui::size(px((width * scale).max(56.)), px((height * scale).max(40.)))
}

impl Conversation {
    pub(super) fn entry(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let environment = Environment::of(window, cx);
        let Some(entry) = self.entries.get(index).cloned() else {
            return Empty.into_any_element();
        };
        let line = |text: String| {
            div()
                .flex()
                .w_full()
                .justify_center()
                .px(px(40.))
                .py(px(7.))
                .text_center()
                .text_size(px(11.))
                .text_color(environment.secondary_label())
                .child(text)
        };
        match &entry.kind {
            EntryKind::Hidden => Empty.into_any_element(),
            EntryKind::Event(text) => line(text.clone()).into_any_element(),
            EntryKind::Day(time) => line(theme::day(*time))
                .pt(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element(),
            EntryKind::NewMessages => {
                // At the very end, it would only say that there is nothing new.
                let has_more = self.entries[index + 1..].iter().any(
                    |entry| matches!(&entry.kind, EntryKind::Message(message) if !message.is_own),
                );
                if !has_more {
                    return Empty.into_any_element();
                }
                let rule = || {
                    div()
                        .flex_1()
                        .h(px(1.))
                        .bg(environment.accent.opacity(0.35))
                };
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .px(px(20.))
                    .py(px(10.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(environment.accent)
                    .child(rule())
                    .child("New messages")
                    .child(rule())
                    .into_any_element()
            }
            EntryKind::Start => self.beginning(&environment, cx).into_any_element(),
            EntryKind::Message(message) => {
                let position = position(&self.entries, index);
                self.message(&entry.key, message, position, &environment, cx)
                    .into_any_element()
            }
        }
    }

    /// What is above the first message.
    fn beginning(&self, environment: &Environment, cx: &mut Context<Self>) -> impl IntoElement {
        let room = self.summary.clone();
        div()
            .flex()
            .flex_col()
            .w_full()
            .items_center()
            .gap(px(4.))
            .pt(px(26.))
            .pb(px(14.))
            .px(px(40.))
            .child(avatar(
                room.partner
                    .as_ref()
                    .map_or(room.id.as_str(), |id| id.as_str()),
                &room.name,
                room.avatar.as_ref(),
                76.,
                cx,
            ))
            .child(
                div()
                    .pt(px(8.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(room.name.clone()),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(environment.secondary_label())
                    .child(match (&room.topic, room.is_direct) {
                        (Some(topic), _) => topic.clone(),
                        (None, true) => {
                            format!("This is the start of your conversation with {}.", room.name)
                        }
                        (None, false) => format!("This is the start of {}.", room.name),
                    }),
            )
    }

    fn message(
        &self,
        key: &str,
        message: &Message,
        position: Position,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_own = message.is_own;
        let is_group = !self.summary.is_direct;
        let group: SharedString = format!("message-{key}").into();
        let is_menu_open = self.menu_is_for(&message.id);

        let bubble = self.bubble(key, message, position, environment, cx);
        let actions = self.actions(key, message, environment, cx).map(|actions| {
            if is_menu_open {
                actions
            } else {
                actions
                    .invisible()
                    .group_hover(group.clone(), |actions| actions.visible())
            }
        });
        let row = div()
            .flex()
            .max_w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .map(|row| {
                if is_own {
                    row.children(actions).child(bubble)
                } else {
                    row.child(bubble).children(actions)
                }
            });

        let reactions =
            (!message.reactions.is_empty()).then(|| self.reactions(message, environment, cx));
        let is_newest_own = is_own && self.is_newest_own(message);
        let status = (position.is_last || message.delivery == Delivery::Failed)
            .then(|| self.status(message, is_newest_own, environment, cx));

        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .when(is_own, |column| column.items_end())
            .when(!is_own, |column| column.items_start())
            .when(!is_own && is_group && position.is_first, |column| {
                column.child(
                    div()
                        .pl(px(12.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::name_color(message.sender.id.as_str(), environment))
                        .child(message.sender.name.clone()),
                )
            })
            .child(row)
            .children(reactions)
            .children(status);

        div()
            .id(group.clone())
            .group(group)
            .flex()
            .w_full()
            .px(px(18.))
            .pt(px(if position.is_first { 8. } else { 1.5 }))
            .gap(px(8.))
            .items_end()
            .when(self.is_highlighted(message), |row| {
                row.bg(environment.accent.opacity(0.14))
            })
            .when(!is_own && is_group, |row| {
                row.child(div().flex_none().w(px(AVATAR)).pb(px(17.)).when(
                    position.is_last,
                    |place| {
                        place.child(avatar(
                            message.sender.id.as_str(),
                            &message.sender.name,
                            message.sender.avatar.as_ref(),
                            AVATAR,
                            cx,
                        ))
                    },
                ))
            })
            .child(column)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let message = message.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        this.open_menu(message.clone(), event.position, cx);
                    }
                }),
            )
    }

    fn bubble(
        &self,
        key: &str,
        message: &Message,
        position: Position,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const ROUND: f32 = 17.;
        const TIGHT: f32 = 6.;

        let is_own = message.is_own;
        let ink = if is_own {
            Ink {
                text: rgb(0xffffff).into(),
                faint: hsla(0., 0., 1., 0.75),
                link: rgb(0xffffff).into(),
                fill: hsla(0., 0., 0., 0.2),
            }
        } else {
            Ink {
                text: environment.label(),
                faint: environment.secondary_label(),
                link: environment.accent,
                fill: environment.label().opacity(0.09),
            }
        };
        let surface = if is_own {
            // An unsent message isn't quite there yet.
            environment.accent.opacity(match message.delivery {
                Delivery::Sending => 0.7,
                _ => 1.,
            })
        } else {
            theme::bubble(environment)
        };
        // Bubbles of the same person lean on each other at the side they are on.
        let radius = |is_edge: bool| px(if is_edge { ROUND } else { TIGHT });
        let (above, below) = (radius(position.is_first), radius(position.is_last));
        let round = px(ROUND);
        let shape = |bubble: Div| {
            if is_own {
                bubble
                    .rounded_tl(round)
                    .rounded_bl(round)
                    .rounded_tr(above)
                    .rounded_br(below)
            } else {
                bubble
                    .rounded_tr(round)
                    .rounded_br(round)
                    .rounded_tl(above)
                    .rounded_bl(below)
            }
        };
        let frame = || {
            shape(div())
                .flex()
                .flex_col()
                .min_w_0()
                .max_w(px(540.))
                .gap(px(6.))
                .px(px(12.))
                .py(px(7.))
                .bg(surface)
                .text_color(ink.text)
                .when(message.mentions_me, |bubble| {
                    bubble
                        .border_1()
                        .border_color(environment.accent.opacity(0.8))
                })
        };
        let quote = message.reply.as_ref().map(|quote| {
            let id = quote.event_id.clone();
            let (name, text) = quote.content.clone().unwrap_or_default();
            div()
                .id(SharedString::from(format!("quote-{key}")))
                .flex()
                .flex_col()
                .min_w(px(80.))
                .max_w(px(420.))
                .pl(px(8.))
                .pr(px(8.))
                .py(px(4.))
                .rounded(px(8.))
                .border_l_2()
                .border_color(ink.link.opacity(0.8))
                .bg(ink.fill)
                .text_size(px(11.5))
                .line_height(px(15.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.reveal(&id, cx)))
                .when(quote.content.is_none(), |quote| {
                    quote.child(div().text_color(ink.faint).child("Loading…"))
                })
                .when(!name.is_empty(), |quote| {
                    quote.child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                })
                .when(!text.is_empty(), |quote| {
                    quote.child(div().truncate().text_color(ink.faint).child(text))
                })
        });
        let quiet = |text: &'static str, symbol: Symbol| {
            shape(div())
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(7.))
                .border_1()
                .border_color(environment.fill())
                .text_size(px(12.))
                .text_color(environment.secondary_label())
                .child(symbol.view().point_size(px(12.)))
                .child(text)
                .into_any_element()
        };

        match &message.body {
            Body::Text { rich, is_jumbo, .. } if *is_jumbo && message.reply.is_none() => rich_text(
                key,
                rich,
                Ink {
                    text: environment.label(),
                    ..ink
                },
                38.,
            )
            .px(px(4.))
            .into_any_element(),
            Body::Text { rich, .. } => frame()
                .children(quote)
                .child(rich_text(key, rich, ink, 13.5))
                .into_any_element(),
            Body::Notice(rich) => frame()
                .opacity(0.8)
                .children(quote)
                .child(rich_text(key, rich, ink, 13.))
                .into_any_element(),
            Body::Emote(rich) => frame()
                .children(quote)
                .child(
                    div()
                        .flex()
                        .gap(px(5.))
                        .italic()
                        .text_size(px(13.5))
                        .line_height(px(13.5 * 1.38))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(message.sender.name.clone()),
                        )
                        .child(rich_text(key, rich, ink, 13.5)),
                )
                .into_any_element(),
            Body::Picture {
                media,
                size,
                caption,
            } => {
                let picture = self.picture(key, media, *size, environment, cx);
                if quote.is_none() && caption.is_none() {
                    picture
                } else {
                    let width = picture_size(*size).width;
                    frame()
                        .p(px(4.))
                        .children(quote)
                        .child(picture)
                        .children(caption.as_ref().map(|caption| {
                            rich_text(key, caption, ink, 13.5)
                                .max_w(width.max(px(200.)))
                                .px(px(8.))
                                .pb(px(3.))
                        }))
                        .into_any_element()
                }
            }
            Body::File {
                media,
                kind,
                caption,
            } => frame()
                .children(quote)
                .child(self.file(key, media, *kind, ink, cx))
                .children(
                    caption
                        .as_ref()
                        .map(|caption| rich_text(key, caption, ink, 13.5)),
                )
                .into_any_element(),
            Body::Deleted => quiet("Message deleted", Symbol::TRASH),
            Body::Locked => quiet("Waiting for the key to this message", theme::LOCK),
            Body::Unsupported(text) => frame()
                .children(quote)
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(ink.faint)
                        .child(text.clone()),
                )
                .into_any_element(),
        }
    }

    fn picture(
        &self,
        key: &str,
        media: &Media,
        size: Option<(u32, u32)>,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SIDE: Option<u32> = Some(800);

        let shown = picture_size(size);
        let image = picture(&media.source, SIDE, cx);
        let failed = has_failed(&media.source, SIDE, cx);
        let radius = px(15.);
        let opened = media.clone();
        div()
            .id(SharedString::from(format!("picture-{key}")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(shown.width)
            .h(shown.height)
            .rounded(radius)
            .overflow_hidden()
            .bg(environment.fill())
            .cursor_pointer()
            .role(Role::Image)
            .aria_label(media.name.clone())
            .map(|frame| match image {
                Some(image) => frame.child(
                    img(image)
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Cover),
                ),
                None if failed => frame.child(
                    div()
                        .text_size(px(12.))
                        .text_color(environment.secondary_label())
                        .child("Couldn’t load this picture"),
                ),
                None => frame.child(dots("loading", environment.secondary_label())),
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ConversationEvent::View(opened.clone()));
            }))
            .into_any_element()
    }

    fn file(
        &self,
        key: &str,
        media: &Media,
        kind: FileKind,
        ink: Ink,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_downloading = self.is_downloading(key);
        let (saved, id) = (media.clone(), key.to_owned());
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w(px(200.))
            .py(px(2.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .size(px(36.))
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(ink.fill)
                    .child(
                        match kind {
                            FileKind::Video => theme::FILM,
                            FileKind::Audio => theme::MUSIC,
                            FileKind::Document => theme::DOCUMENT,
                        }
                        .view()
                        .point_size(px(17.))
                        .color(ink.text),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(16.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(media.name.clone()),
                    )
                    .children(media.length.map(|length| {
                        div()
                            .text_size(px(11.))
                            .text_color(ink.faint)
                            .child(theme::bytes(length))
                    })),
            )
            .child(if is_downloading {
                dots(SharedString::from(format!("downloading-{key}")), ink.faint).into_any_element()
            } else {
                icon_button(
                    SharedString::from(format!("download-{key}")),
                    "Save to Downloads",
                    theme::DOWNLOAD,
                    30.,
                )
                .label_color(ink.text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.download(id.clone(), saved.clone(), cx);
                }))
                .into_any_element()
            })
    }

    /// The buttons that appear next to a message.
    fn actions(
        &self,
        key: &str,
        message: &Message,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let is_there =
            message.event_id.is_some() && !matches!(message.body, Body::Deleted | Body::Locked);
        if !is_there {
            return None;
        }
        let id = |name: &str| SharedString::from(format!("{name}-{key}"));
        let (reacted, replied, more) = (message.id.clone(), message.clone(), message.clone());
        let secondary = environment.secondary_label();
        Some(
            div()
                .flex()
                .flex_none()
                .child(
                    quiet_button(id("react"), "React", theme::SMILE, secondary).on_click(
                        cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.open_reactions(reacted.clone(), event.position(), cx);
                        }),
                    ),
                )
                .when(message.can_be_replied_to, |actions| {
                    actions.child(
                        quiet_button(id("reply"), "Reply", theme::REPLY, secondary).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.reply_to(&replied, window, cx);
                            }),
                        ),
                    )
                })
                .child(
                    quiet_button(id("more"), "More", Symbol::ELLIPSIS, secondary).on_click(
                        cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.open_menu(more.clone(), event.position(), cx);
                        }),
                    ),
                ),
        )
    }

    fn reactions(
        &self,
        message: &Message,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .px(px(6.))
            .children(message.reactions.iter().map(|reaction| {
                let (id, key) = (message.id.clone(), reaction.key.clone());
                let count = reaction.names.len();
                div()
                    .id(SharedString::from(reaction.key.clone()))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(23.))
                    .px(px(8.))
                    .rounded_full()
                    .border_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .cursor_pointer()
                    .map(|chip| {
                        if reaction.is_mine {
                            chip.bg(environment.accent.opacity(0.2))
                                .border_color(environment.accent.opacity(0.6))
                        } else {
                            chip.bg(theme::bubble(environment))
                                .border_color(theme::hairline(environment))
                        }
                    })
                    .role(Role::Button)
                    .aria_label(format!("{} {count}", reaction.key))
                    .child(div().max_w(px(120.)).truncate().child(reaction.key.clone()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(environment.secondary_label())
                            .child(count.to_string()),
                    )
                    .tooltip(tip(reaction.names.join(", ")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.react(id.clone(), key.clone(), cx);
                    }))
            }))
    }

    /// When a message was sent, and what became of it.
    fn status(
        &self,
        message: &Message,
        is_newest_own: bool,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(10.))
            .text_size(px(10.5))
            .line_height(px(14.))
            .text_color(environment.secondary_label());
        if message.delivery == Delivery::Failed {
            let (retried, deleted) = (message.id.clone(), message.id.clone());
            let link = |id: &'static str, title: &'static str| {
                div()
                    .id(id)
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .role(Role::Button)
                    .child(title)
            };
            return row
                .text_color(theme::red(environment))
                .child(theme::WARNING.view().point_size(px(11.)))
                .child("Not sent")
                .child(
                    link("retry", "Try again").on_click(cx.listener(move |this, _, _, cx| {
                        this.retry(retried.clone(), cx);
                    })),
                )
                .child(
                    link("discard", "Delete").on_click(cx.listener(move |this, _, _, cx| {
                        this.delete(deleted.clone(), cx);
                    })),
                )
                .into_any_element();
        }
        let mut text = theme::clock(message.time);
        if message.is_edited {
            text.push_str(" · Edited");
        }
        if is_newest_own {
            text.push_str(match message.delivery {
                Delivery::Sending => " · Sending…",
                _ if self.summary.is_direct && self.is_read(message) => " · Read",
                _ => " · Sent",
            });
        }
        let readers = (!self.summary.is_direct && !message.readers.is_empty()).then(|| {
            let names: Vec<_> = message
                .readers
                .iter()
                .map(|reader| reader.name.as_str())
                .collect();
            let names = format!("Read by {}", names.join(", "));
            let more = message.readers.len().saturating_sub(5);
            div()
                .id(SharedString::from(format!(
                    "readers-{}",
                    message.time.get()
                )))
                .flex()
                .items_center()
                .gap(px(2.))
                .children(message.readers.iter().take(5).map(|reader| {
                    avatar(
                        reader.id.as_str(),
                        &reader.name,
                        reader.avatar.as_ref(),
                        14.,
                        cx,
                    )
                    .into_any_element()
                }))
                .when(more > 0, |row| row.child(format!("+{more}")))
                .tooltip(tip(names))
        });
        row.child(text).children(readers).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::picture_size;
    use havasu_ui::gpui::px;

    #[test]
    fn pictures_fit() {
        let size = |width, height| {
            let size = picture_size(Some((width, height)));
            (size.width, size.height)
        };
        assert_eq!(size(720, 360), (px(360.), px(180.)));
        assert_eq!(size(100, 80), (px(100.), px(80.)));
        assert_eq!(size(680, 1360), (px(170.), px(340.)));
        assert_eq!(size(4, 4), (px(56.), px(40.)));
    }
}
