//! The window, and what its menus and keys do.

use super::{
    chat::{Chat, SignedOut},
    login::{Login, SignedIn},
    settings_store::{Preferences, delete_session, load_session, save_session},
    theme,
    widgets::dots,
};
use crate::matrix::{
    self,
    account::Account,
    session::{Saved, restore},
};
use havasu_ui::{
    WindowButtons, edit,
    gpui::prelude::*,
    gpui::{Menu, MenuItem, *},
    prelude::{
        Backdrop, Button, Environment, Glass, GlassEffectExt as _, GlassShape, GlassWindow, Toolbar,
    },
    shortcut,
};
use matrix_sdk::{Client, ruma::RoomId};

/// Where the shortcuts work.
pub const CONTEXT: &str = "Bisbee";

actions!(
    bisbee,
    [
        NewConversation,
        Find,
        OpenSettings,
        ToggleDetails,
        NextConversation,
        PreviousConversation,
        Cancel,
        Quit,
    ]
);

/// Shows the conversation at this place of the list.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = bisbee, no_json)]
pub struct ShowConversation(pub usize);

enum Screen {
    /// Opening the session of the last time.
    Restoring,
    /// That didn't work, but the session may still be fine.
    Broken(Saved, String),
    SignedOut(Entity<Login>, #[allow(unused)] Subscription),
    SignedIn(Entity<Chat>, #[allow(unused)] Subscription),
}

pub struct Bisbee {
    screen: Screen,
}

/// Opens the app's window.
pub fn launch(cx: &mut App) {
    edit::bind_keys(cx);
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new(shortcut!("n"), NewConversation, context),
        KeyBinding::new(shortcut!("k"), Find, context),
        KeyBinding::new(shortcut!("f"), Find, context),
        KeyBinding::new(shortcut!(","), OpenSettings, context),
        KeyBinding::new(shortcut!("i"), ToggleDetails, context),
        KeyBinding::new("ctrl-tab", NextConversation, context),
        KeyBinding::new("ctrl-shift-tab", PreviousConversation, context),
        KeyBinding::new("alt-down", NextConversation, context),
        KeyBinding::new("alt-up", PreviousConversation, context),
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new(shortcut!("q"), Quit, None),
    ]);
    const NUMBERS: [&str; 9] = [
        shortcut!("1"),
        shortcut!("2"),
        shortcut!("3"),
        shortcut!("4"),
        shortcut!("5"),
        shortcut!("6"),
        shortcut!("7"),
        shortcut!("8"),
        shortcut!("9"),
    ];
    cx.bind_keys(
        NUMBERS
            .iter()
            .enumerate()
            .map(|(index, key)| KeyBinding::new(key, ShowConversation(index), context)),
    );
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus([
        Menu::new("Bisbee").items([
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Quit Bisbee", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("New Conversation", NewConversation)]),
        Menu::new("Edit").items(edit::menu_items()),
        Menu::new("Go").items([
            MenuItem::action("Find a Conversation", Find),
            MenuItem::action("Next Conversation", NextConversation),
            MenuItem::action("Previous Conversation", PreviousConversation),
            MenuItem::separator(),
            MenuItem::action("Show Details", ToggleDetails),
        ]),
    ]);
    Preferences::load(cx);
    GlassWindow::new("Bisbee")
        .size(1120., 740.)
        .min_size(780., 520.)
        .app_id("com.pinaltech.Bisbee")
        .backdrop(Backdrop::Opaque)
        .open(cx, |window, cx| cx.new(|cx| Bisbee::new(window, cx)));
}

/// What is behind everything else.
pub fn backdrop(wallpaper: usize, environment: &Environment) -> impl IntoElement + use<> {
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(theme::background(environment))
        .children(theme::wallpaper(wallpaper, environment.dark).map(|image| {
            img(image)
                .absolute()
                .size_full()
                .object_fit(ObjectFit::Cover)
        }))
}

/// The app's icon.
pub fn logo(size: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .size(px(size))
        .items_center()
        .justify_center()
        .rounded(px(size * 0.26))
        .shadow_md()
        .bg(linear_gradient(
            160.,
            linear_color_stop(rgb(0x5ec8ff), 0.),
            linear_color_stop(rgb(0x2464e8), 1.),
        ))
        .child(
            theme::BUBBLES
                .view()
                .point_size(px(size * 0.56))
                .color(gpui::white()),
        )
}

impl Bisbee {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let weak = cx.weak_entity();
        cx.on_system_notification_response(move |response, cx| {
            let Ok(id) = RoomId::parse(response.tag.as_ref()) else {
                return;
            };
            cx.activate(true);
            _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                _ = weak.update(cx, |this, cx| {
                    if let Screen::SignedIn(chat, _) = &this.screen {
                        chat.update(cx, |chat, cx| chat.select(id, window, cx));
                    }
                });
            });
        });
        let loading = load_session(cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = loading.await;
            _ = this.update_in(cx, |this, window, cx| match saved {
                Some(saved) => this.restore(saved, window, cx),
                None => this.show_login(window, cx),
            });
        })
        .detach();
        Self {
            screen: Screen::Restoring,
        }
    }

    fn restore(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Restoring;
        let restored = saved.clone();
        let opening = matrix::run(async move {
            let client = restore(&restored).await?;
            Account::open(client, restored).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = opening.await;
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(account) => this.show_chat(account, window, cx),
                Err(error) => {
                    tracing::warn!("couldn't open the session: {error:#}");
                    this.screen = Screen::Broken(saved, matrix::explain(&error));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let login = cx.new(Login::new);
        let subscription =
            cx.subscribe_in(&login, window, |this, _, event: &SignedIn, window, cx| {
                this.open(event.client.clone(), event.saved.clone(), window, cx);
            });
        self.screen = Screen::SignedOut(login, subscription);
        cx.notify();
    }

    fn open(&mut self, client: Client, saved: Saved, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Restoring;
        save_session(&saved, cx).detach();
        let kept = saved.clone();
        let opening = matrix::run(Account::open(client, saved));
        cx.spawn_in(window, async move |this, cx| {
            let result = opening.await;
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(account) => this.show_chat(account, window, cx),
                Err(error) => {
                    this.screen = Screen::Broken(kept, matrix::explain(&error));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_chat(&mut self, account: Account, window: &mut Window, cx: &mut Context<Self>) {
        let chat = cx.new(|cx| Chat::new(account, window, cx));
        let subscription = cx.subscribe_in(&chat, window, |this, _, _: &SignedOut, window, cx| {
            delete_session(cx);
            this.show_login(window, cx);
        });
        self.screen = Screen::SignedIn(chat, subscription);
        cx.notify();
    }

    fn broken(
        &self,
        saved: &Saved,
        problem: &str,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (retried, forgotten) = (saved.clone(), saved.clone());
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .w(px(380.))
            .p(px(28.))
            .text_size(px(13.))
            .text_center()
            .child(logo(56.))
            .child(
                div()
                    .pt(px(6.))
                    .text_size(px(17.))
                    .font_weight(FontWeight::BOLD)
                    .child("Couldn’t Open Your Messages"),
            )
            .child(
                div()
                    .text_color(environment.secondary_label())
                    .child(format!(
                        "{problem}\n\nIf you sign in again, the messages kept on this device are deleted."
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .pt(px(8.))
                    .child(Button::new("sign-in-again", "Sign In Again").on_click(cx.listener(
                        move |this, _, window, cx| {
                            matrix::session::forget(&forgotten);
                            delete_session(cx);
                            this.show_login(window, cx);
                        },
                    )))
                    .child(
                        Button::new("retry", "Try Again")
                            .button_style(havasu_ui::ButtonStyle::GlassProminent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.restore(retried.clone(), window, cx);
                            })),
                    ),
            )
            .glass_effect(
                "broken",
                Glass::regular(),
                GlassShape::RoundedRectangle(px(28.)),
            )
    }
}

impl Render for Bisbee {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let waiting = |content: AnyElement| {
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .text_color(environment.label())
                .child(backdrop(1, &environment))
                .child(
                    div().relative().child(
                        Toolbar::new("toolbar")
                            .window_buttons(WindowButtons::ARE_LEADING)
                            .spacer()
                            .window_buttons(true),
                    ),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .pb(px(52.))
                        .items_center()
                        .justify_center()
                        .child(content),
                )
                .into_any_element()
        };
        let screen = match &self.screen {
            Screen::Restoring => waiting(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(22.))
                    .child(logo(72.))
                    .child(dots("restoring", environment.secondary_label()))
                    .into_any_element(),
            ),
            Screen::Broken(saved, problem) => waiting(
                self.broken(saved, problem, &environment, cx)
                    .into_any_element(),
            ),
            Screen::SignedOut(login, _) => login.clone().into_any_element(),
            Screen::SignedIn(chat, _) => chat.clone().into_any_element(),
        };
        div()
            .size_full()
            .when_some(font(cx), |mut root, font| {
                // Some fonts have emojis without colors, and must not be asked first.
                root.text_style().font_fallbacks = Some(FontFallbacks::from_fonts(vec![
                    "Noto Color Emoji".into(),
                    "Twitter Color Emoji".into(),
                ]));
                root.font_family(font)
            })
            .child(screen)
    }
}

/// On Linux, there is no font that is sure to be there, so this prefers one that suits the glass.
fn font(cx: &App) -> Option<&'static str> {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        return None;
    }
    static CHOSEN: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| {
        let names = cx.text_system().all_font_names();
        [
            "Inter",
            "Inter Variable",
            "Adwaita Sans",
            "Cantarell",
            "Noto Sans",
            "DejaVu Sans",
        ]
        .into_iter()
        .find(|name| names.iter().any(|other| other == name))
    })
}
