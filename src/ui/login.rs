//! Signing in.

use super::{
    app::backdrop,
    theme,
    widgets::{dots, on_return},
};
use crate::matrix::{
    self,
    session::{Credentials, Saved, Server, discover, sign_in, split_user_id},
};
use futures_channel::oneshot;
use havasu_ui::{Glass, WindowButtons, gpui::*, prelude::*};
use matrix_sdk::Client;
use std::time::Duration;

/// Told when someone has signed in.
pub struct SignedIn {
    pub client: Client,
    pub saved: Saved,
}

pub struct Login {
    is_new: bool,
    server: SharedString,
    user: SharedString,
    password: SharedString,
    repeated: SharedString,
    token: SharedString,
    /// What is known about the server, as soon as it has answered.
    found: Option<Result<Server, String>>,
    looking: Option<Task<()>>,
    signing_in: Option<Task<()>>,
    is_in_browser: bool,
    problem: Option<String>,
}

impl EventEmitter<SignedIn> for Login {}

impl Login {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            is_new: false,
            server: std::env::var("BISBEE_SERVER")
                .unwrap_or_else(|_| "matrix.org".into())
                .into(),
            user: SharedString::default(),
            password: SharedString::default(),
            repeated: SharedString::default(),
            token: SharedString::default(),
            found: None,
            looking: None,
            signing_in: None,
            is_in_browser: false,
            problem: None,
        };
        this.look_for_server(Duration::ZERO, cx);
        this
    }

    fn look_for_server(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.found = None;
        let address = self.server.trim().to_owned();
        if address.is_empty() {
            self.looking = None;
            return;
        }
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let result = matrix::run(discover(address)).await;
            _ = this.update(cx, |this, cx| {
                this.found = Some(result.map_err(|error| matrix::explain(&error)));
                this.looking = None;
                cx.notify();
            });
        }));
    }

    /// What is missing before one can sign in.
    fn obstacle(&self) -> Option<&'static str> {
        if self.server.trim().is_empty() {
            Some("Enter the address of your server.")
        } else if self.user.trim().is_empty() {
            Some("Enter your username.")
        } else if self.password.is_empty() {
            Some("Enter your password.")
        } else if self.is_new && self.password.len() < 8 {
            Some("Choose a password with at least 8 characters.")
        } else if self.is_new && self.password != self.repeated {
            Some("The passwords are different.")
        } else {
            None
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.signing_in.is_some() {
            return;
        }
        if let Some(obstacle) = self.obstacle() {
            self.problem = Some(obstacle.into());
            cx.notify();
            return;
        }
        let (server, user) = split_user_id(&self.server, &self.user);
        let password = self.password.to_string();
        let credentials = if self.is_new {
            Credentials::NewAccount {
                user,
                password,
                token: self.token.trim().to_owned(),
            }
        } else {
            Credentials::Password { user, password }
        };
        self.sign_in(server, credentials, cx);
    }

    fn use_browser(&mut self, cx: &mut Context<Self>) {
        let (sender, receiver) = oneshot::channel();
        self.sign_in(
            self.server.trim().to_owned(),
            Credentials::Browser(sender),
            cx,
        );
        self.is_in_browser = true;
        cx.spawn(async move |_, cx| {
            if let Ok(address) = receiver.await {
                cx.update(|cx| cx.open_url(&address));
            }
        })
        .detach();
    }

    fn sign_in(&mut self, server: String, credentials: Credentials, cx: &mut Context<Self>) {
        self.problem = None;
        let work = matrix::run(sign_in(server, credentials));
        self.signing_in = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |this, cx| {
                this.signing_in = None;
                this.is_in_browser = false;
                match result {
                    Ok((client, saved)) => cx.emit(SignedIn { client, saved }),
                    Err(error) => this.problem = Some(matrix::explain(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn field(
        &self,
        id: &'static str,
        title: &'static str,
        placeholder: &'static str,
        value: &SharedString,
        change: fn(&mut Self, SharedString, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> (TextField, &'static str) {
        let field = TextField::new(id, title, value.clone())
            .placeholder(placeholder)
            .control_size(ControlSize::Large)
            .disabled(self.signing_in.is_some())
            .on_change(cx.listener(move |this, value: &SharedString, _, cx| {
                this.problem = None;
                change(this, value.clone(), cx);
                cx.notify();
            }));
        (field, title)
    }
}

impl Render for Login {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let secondary = environment.secondary_label();
        let is_busy = self.signing_in.is_some();
        let label = |(field, title): (TextField, &'static str)| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(secondary)
                        .child(title),
                )
                .child(field)
        };

        let server = self.field(
            "server",
            "Server",
            "matrix.org",
            &self.server,
            |this, value, cx| {
                this.server = value;
                this.look_for_server(Duration::from_millis(500), cx);
            },
            cx,
        );
        let user = self.field(
            "user",
            "Username",
            "ada or @ada:matrix.org",
            &self.user,
            |this, value, _| this.user = value,
            cx,
        );
        let password = self.field(
            "password",
            "Password",
            "",
            &self.password,
            |this, value, _| this.password = value,
            cx,
        );
        let repeated = self.field(
            "repeated",
            "Password again",
            "",
            &self.repeated,
            |this, value, _| this.repeated = value,
            cx,
        );
        let token = self.field(
            "token",
            "Registration token",
            "Only if your server asks for one",
            &self.token,
            |this, value, _| this.token = value,
            cx,
        );

        let status = {
            let row = div()
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(16.))
                .text_size(px(11.))
                .text_color(secondary);
            match &self.found {
                _ if self.looking.is_some() => row
                    .child(dots("looking", secondary))
                    .child("Looking for the server"),
                Some(Ok(_)) => row
                    .child(
                        Symbol::CHECKMARK
                            .view()
                            .point_size(px(9.))
                            .weight(FontWeight::BOLD)
                            .color(theme::green(&environment)),
                    )
                    .child("Server found"),
                Some(Err(problem)) => row
                    .text_color(theme::red(&environment))
                    .child(div().min_w_0().truncate().child(problem.clone())),
                None => row,
            }
        };
        let (takes_passwords, has_sso) = match &self.found {
            Some(Ok(server)) => (server.takes_passwords, server.has_sso),
            _ => (true, false),
        };
        // An account can be made even where passwords are not for signing in.
        let has_form = takes_passwords || self.is_new;

        let form = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(label(server))
                    .child(status),
            )
            .when(has_form, |form| {
                form.child(label((user.0.focused(), user.1)))
                    .child(label((password.0.secure(true), password.1)))
            })
            .when(self.is_new, |form| {
                form.child(label((repeated.0.secure(true), repeated.1)))
                    .child(label(token))
            });

        let view = cx.entity();
        let submit = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| view.update(cx, |this, cx| this.submit(cx))
        };
        let tint = if environment.dark {
            hsla(0.67, 0.08, 0.13, 0.55)
        } else {
            gpui::white().opacity(0.55)
        };
        // A low window has no room for generous spacing.
        let is_low = window.viewport_size().height < px(640.);
        let card = div()
            .id("login")
            .flex()
            .flex_col()
            .w(px(372.))
            .flex_none()
            .px(px(28.))
            .py(px(if is_low { 18. } else { 28. }))
            .gap(px(if is_low { 12. } else { 18. }))
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.))
                    .child(super::app::logo(if is_low { 44. } else { 64. }))
                    .child(
                        div()
                            .pt(px(if is_low { 2. } else { 8. }))
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .child("Welcome to Bisbee"),
                    )
                    .child(
                        div()
                            .text_color(secondary)
                            .child("Private conversations on Matrix"),
                    ),
            )
            .child(
                div().flex().justify_center().child(
                    SegmentedPicker::new(
                        "login-kind",
                        ["Sign In", "Create Account"],
                        usize::from(self.is_new),
                    )
                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                        this.is_new = *index == 1;
                        this.problem = None;
                        cx.notify();
                    })),
                ),
            )
            .child(on_return(form, submit.clone()))
            .children(self.problem.clone().map(|problem| {
                div()
                    .flex()
                    .gap(px(8.))
                    .p(px(10.))
                    .rounded(px(12.))
                    .bg(theme::red(&environment).opacity(0.12))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(theme::red(&environment))
                    .child(
                        div()
                            .flex_none()
                            .pt(px(1.))
                            .child(theme::WARNING.view().point_size(px(13.))),
                    )
                    .child(div().min_w_0().child(problem))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .when(has_form, |buttons| {
                        buttons.child(
                            Button::new(
                                "submit",
                                match (is_busy && !self.is_in_browser, self.is_new) {
                                    (true, false) => "Signing In…",
                                    (true, true) => "Creating Account…",
                                    (false, false) => "Sign In",
                                    (false, true) => "Create Account",
                                },
                            )
                            .button_style(ButtonStyle::GlassProminent)
                            .frame(px(316.), px(36.))
                            .disabled(is_busy)
                            .on_click(move |_, window, cx| submit(window, cx)),
                        )
                    })
                    .when(has_sso && !self.is_new, |buttons| {
                        buttons.child(
                            Button::new("browser", "Continue in Browser")
                                .symbol(theme::GLOBE)
                                .frame(px(316.), px(36.))
                                .disabled(is_busy)
                                .on_click(cx.listener(|this, _, _, cx| this.use_browser(cx))),
                        )
                    })
                    .when(is_busy, |buttons| {
                        buttons.child(
                            div()
                                .flex()
                                .justify_center()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .text_color(secondary)
                                .when(self.is_in_browser, |row| {
                                    row.child("Finish signing in in your browser")
                                })
                                .child(dots("signing-in", secondary))
                                .child(
                                    div()
                                        .id("cancel")
                                        .cursor_pointer()
                                        .role(Role::Button)
                                        .text_color(environment.accent)
                                        .child("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.signing_in = None;
                                            this.is_in_browser = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
            .glass_effect(
                "login-glass",
                Glass::regular().tint(tint),
                GlassShape::RoundedRectangle(px(30.)),
            );

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_color(environment.label())
            .child(backdrop(1, &environment))
            .child(
                div().relative().flex_none().child(
                    Toolbar::new("login-toolbar")
                        .window_buttons(WindowButtons::ARE_LEADING)
                        .spacer()
                        .window_buttons(true),
                ),
            )
            .child(
                div()
                    .id("login-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .min_h_full()
                            .pb(px(if is_low { 16. } else { 36. }))
                            .items_center()
                            .justify_center()
                            .child(card),
                    ),
            )
    }
}
