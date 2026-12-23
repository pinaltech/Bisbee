//! Choosing an emoji.

use super::{theme, widgets::on_return};
use emojis::{Emoji, Group};
use havasu_ui::{gpui::*, prelude::*};

const COLUMNS: usize = 9;
const CELL: f32 = 34.;

/// Told when an emoji was chosen.
pub struct Chosen(pub &'static str);

pub struct EmojiPicker {
    search: SharedString,
    group: usize,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<Chosen> for EmojiPicker {}

const GROUPS: [(&str, &str, Group); 9] = [
    ("😀", "Smileys", Group::SmileysAndEmotion),
    ("👋", "People", Group::PeopleAndBody),
    ("🐻", "Animals and nature", Group::AnimalsAndNature),
    ("🍎", "Food and drink", Group::FoodAndDrink),
    ("✈️", "Travel and places", Group::TravelAndPlaces),
    ("⚽", "Activities", Group::Activities),
    ("💡", "Objects", Group::Objects),
    ("❤️", "Symbols", Group::Symbols),
    ("🏁", "Flags", Group::Flags),
];

/// Whether most computers have this one by now.
fn is_known(emoji: &Emoji) -> bool {
    let version = emoji.unicode_version();
    (version.major(), version.minor()) <= (15, 0)
}

fn find(search: &str) -> Vec<&'static Emoji> {
    let search = search.trim().to_lowercase();
    let mut found: Vec<_> = emojis::iter()
        .filter(|emoji| is_known(emoji))
        .filter_map(|emoji| {
            let name = emoji.name().to_lowercase();
            let rank = if name == search || emoji.shortcodes().any(|code| code == search) {
                0
            } else if name.starts_with(&search)
                || emoji.shortcodes().any(|code| code.starts_with(&search))
            {
                1
            } else if name.contains(&search)
                || emoji.shortcodes().any(|code| code.contains(&search))
            {
                2
            } else {
                return None;
            };
            Some((rank, emoji))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, emoji)| emoji).collect()
}

impl EmojiPicker {
    pub fn new() -> Self {
        Self {
            search: SharedString::default(),
            group: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn shown(&self) -> Vec<&'static Emoji> {
        if self.search.trim().is_empty() {
            GROUPS[self.group]
                .2
                .emojis()
                .filter(|emoji| is_known(emoji))
                .collect()
        } else {
            find(&self.search)
        }
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let shown = self.shown();
        let rows = shown.len().div_ceil(COLUMNS);
        let is_searching = !self.search.trim().is_empty();
        let hover = environment.fill();
        // Return chooses the first one that was found.
        let first = shown.first().copied().filter(|_| is_searching);
        let view = cx.entity();
        div()
            .flex()
            .flex_col()
            .w(px(CELL * COLUMNS as f32 + 20.))
            .h(px(330.))
            .p(px(10.))
            .gap(px(8.))
            .child(on_return(
                div().child(
                    TextField::new("emoji-search", "Find an emoji", self.search.clone())
                        .placeholder("Find an emoji")
                        .symbol(Symbol::SEARCH)
                        .capsule()
                        .focused()
                        .on_change(cx.listener(|this, search: &SharedString, _, cx| {
                            this.search = search.clone();
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            cx.notify();
                        })),
                ),
                move |_, cx| {
                    if let Some(emoji) = first {
                        view.update(cx, |_, cx| cx.emit(Chosen(emoji.as_str())));
                    }
                },
            ))
            .child(if shown.is_empty() {
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(environment.secondary_label())
                    .child("No such emoji")
                    .into_any_element()
            } else {
                uniform_list(
                    "emojis",
                    rows,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|row| {
                                let start = row * COLUMNS;
                                let end = (start + COLUMNS).min(shown.len());
                                div().flex().h(px(CELL)).children(
                                    shown[start..end].iter().copied().map(|emoji| {
                                        div()
                                            .id(emoji.as_str())
                                            .flex()
                                            .size(px(CELL))
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(9.))
                                            .text_size(px(21.))
                                            .cursor_pointer()
                                            .role(Role::Button)
                                            .aria_label(emoji.name())
                                            .hover(move |cell| cell.bg(hover))
                                            .child(emoji.as_str())
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(Chosen(emoji.as_str()));
                                            }))
                                    }),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .into_any_element()
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(theme::hairline(&environment))
                    .children(GROUPS.iter().enumerate().map(|(index, (icon, title, _))| {
                        let is_selected = index == self.group && !is_searching;
                        div()
                            .id(*title)
                            .flex()
                            .size(px(28.))
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .text_size(px(15.))
                            .cursor_pointer()
                            .role(Role::Tab)
                            .aria_label(*title)
                            .when(is_selected, |tab| tab.bg(environment.fill()))
                            .when(!is_selected, |tab| tab.opacity(0.65))
                            .child(*icon)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group = index;
                                this.search = SharedString::default();
                                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            }))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn finds_the_best_match_first() {
        assert_eq!(find("tada")[0].as_str(), "🎉");
        assert_eq!(find("Red Heart")[0].as_str(), "❤️");
        assert!(find("no such thing").is_empty());
    }
}
