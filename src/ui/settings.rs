//! What can be changed about the account and the app.

use super::{
    pictures::avatar,
    settings_store::Preferences,
    theme,
    widgets::{dots, form_row, group, icon_button, on_return, sheet_title},
};
use crate::matrix::{
    self,
    account::{Account, Security},
    profile::{Device, OwnProfile},
};
use havasu_ui::{gpui::*, prelude::*};
use matrix_sdk::encryption::recovery::RecoveryState;

pub enum SettingsEvent {
    Close,
    SignOut,
    /// Verify this device with another one.
    Verify,
    ProfileChanged,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Profile,
    Appearance,
    Security,
}

pub struct Settings {
    account: Account,
    page: Page,
    profile: OwnProfile,
    name: SharedString,
    security: Security,
    devices: Vec<Device>,
    recovery_key: Option<SharedString>,
    entered_key: SharedString,
    was_copied: bool,
    working: Option<Task<()>>,
    problem: Option<String>,
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    pub fn new(
        account: Account,
        page: Page,
        profile: OwnProfile,
        security: Security,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = Self {
            account,
            page,
            name: profile.name.clone().into(),
            profile,
            security,
            devices: Vec::new(),
            recovery_key: None,
            entered_key: SharedString::default(),
            was_copied: false,
            working: None,
            problem: None,
        };
        this.load_devices(cx);
        this
    }

    fn load_devices(&self, cx: &mut Context<Self>) {
        let loading = matrix::run(self.account.clone().load_devices());
        cx.spawn(async move |this, cx| match loading.await {
            Ok(devices) => {
                _ = this.update(cx, |this, cx| {
                    this.devices = devices;
                    cx.notify();
                });
            }
            Err(error) => tracing::warn!("no devices: {error:#}"),
        })
        .detach();
    }

    pub fn set_security(&mut self, security: Security, cx: &mut Context<Self>) {
        self.security = security;
        self.load_devices(cx);
        cx.notify();
    }

    pub fn set_profile(&mut self, profile: OwnProfile, cx: &mut Context<Self>) {
        self.profile = profile;
        cx.notify();
    }

    fn work<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = anyhow::Result<T>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.working.is_some() {
            return;
        }
        self.problem = None;
        let work = matrix::run(work);
        self.working = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |this, cx| {
                this.working = None;
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) => this.problem = Some(matrix::explain(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.trim().to_owned();
        if name.is_empty() || name == self.profile.name {
            return;
        }
        self.work(
            self.account.clone().set_name(name),
            |_, (), cx| cx.emit(SettingsEvent::ProfileChanged),
            cx,
        );
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = paths.await;
            _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(path) = paths.pop() {
                        this.set_picture(path, cx);
                    }
                }
                Ok(Err(error)) => {
                    this.problem = Some(format!("Couldn’t open the file chooser ({error})."));
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    fn set_picture(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.work(
            self.account.clone().set_picture(path),
            |_, (), cx| cx.emit(SettingsEvent::ProfileChanged),
            cx,
        );
    }

    fn recover(&mut self, cx: &mut Context<Self>) {
        let key = self.entered_key.trim().to_owned();
        if key.is_empty() {
            return;
        }
        self.work(
            self.account.clone().recover(key),
            |this, (), _| this.entered_key = SharedString::default(),
            cx,
        );
    }

    fn profile_page(&self, environment: &Environment, cx: &mut Context<Self>) -> Div {
        let secondary = environment.secondary_label();
        let name = self.name.trim();
        let is_changed = !name.is_empty() && name != self.profile.name;
        let view = cx.entity();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .id("picture")
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        if let Some(path) = paths.paths().first() {
                            this.set_picture(path.clone(), cx);
                        }
                    }))
                    .child(avatar(
                        self.account.user_id.as_str(),
                        &self.profile.name,
                        self.profile.avatar.as_ref(),
                        84.,
                        cx,
                    ))
                    .child(
                        Button::new("choose-picture", "Change Picture…")
                            .control_size(ControlSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_picture(cx))),
                    ),
            )
            .child(
                group(environment)
                    .child(form_row(
                        "Name",
                        div()
                            .flex()
                            .gap(px(8.))
                            .w(px(290.))
                            .child(on_return(
                                div().flex_1().child(
                                    TextField::new("name", "Name", self.name.clone()).on_change(
                                        cx.listener(|this, name: &SharedString, _, cx| {
                                            this.name = name.clone();
                                            cx.notify();
                                        }),
                                    ),
                                ),
                                move |_, cx| view.update(cx, |this, cx| this.save_name(cx)),
                            ))
                            .child(
                                Button::new("save-name", "Save")
                                    .disabled(!is_changed || self.working.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                            ),
                    ))
                    .child(div().h(px(1.)).bg(theme::hairline(environment)))
                    .child(form_row(
                        "Address",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .text_color(secondary)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(self.account.user_id.to_string()),
                            )
                            .child(
                                Button::new("copy-address", "Copy")
                                    .control_size(ControlSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.account.user_id.to_string(),
                                        ));
                                    })),
                            ),
                    ))
                    .child(div().h(px(1.)).bg(theme::hairline(environment)))
                    .child(form_row(
                        "Server",
                        div()
                            .text_color(secondary)
                            .child(self.account.saved.homeserver.clone()),
                    )),
            )
            .child(
                div().flex().justify_center().child(
                    Button::new("sign-out", "Sign Out…")
                        .label_color(theme::red(environment))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::SignOut))),
                ),
            )
    }

    fn appearance_page(&self, environment: &Environment, cx: &mut Context<Self>) -> Div {
        let preferences = Preferences::of(cx);
        let line = || div().h(px(1.)).bg(theme::hairline(environment));
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                group(environment)
                    .child(form_row(
                        "Appearance",
                        SegmentedPicker::new(
                            "appearance",
                            ["Automatic", "Light", "Dark"],
                            preferences.appearance,
                        )
                        .on_change(|index, _, cx| {
                            Preferences::change(cx, |preferences| preferences.appearance = *index);
                        }),
                    ))
                    .child(line())
                    .child(form_row(
                        "Accent color",
                        div()
                            .flex()
                            .gap(px(7.))
                            .children(theme::ACCENTS.iter().enumerate().map(
                                |(index, (name, color))| {
                                    let is_chosen = index == preferences.accent;
                                    div()
                                        .id(*name)
                                        .flex()
                                        .size(px(22.))
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .role(Role::RadioButton)
                                        .aria_label(*name)
                                        .border_2()
                                        .border_color(if is_chosen {
                                            Hsla::from(rgb(*color))
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .child(div().size(px(14.)).rounded_full().bg(rgb(*color)))
                                        .on_click(move |_, _, cx| {
                                            Preferences::change(cx, |preferences| {
                                                preferences.accent = index;
                                            });
                                        })
                                },
                            )),
                    )),
            )
            .child(theme::heading("Background", environment).pl(px(4.)))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .children(theme::WALLPAPERS.iter().enumerate().map(|(index, name)| {
                        let is_chosen = index == preferences.wallpaper;
                        div()
                            .id(*name)
                            .flex()
                            .flex_col()
                            .flex_1()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .role(Role::RadioButton)
                            .aria_label(*name)
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(66.))
                                    .rounded(px(13.))
                                    .overflow_hidden()
                                    .bg(theme::background(environment))
                                    .border_2()
                                    .border_color(if is_chosen {
                                        environment.accent
                                    } else {
                                        theme::hairline(environment)
                                    })
                                    .children(theme::wallpaper(index, environment.dark).map(
                                        |image| {
                                            img(image)
                                                .size_full()
                                                .rounded(px(11.))
                                                .object_fit(ObjectFit::Cover)
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .when(is_chosen, |name| name.font_weight(FontWeight::SEMIBOLD))
                                    .child(*name),
                            )
                            .on_click(move |_, _, cx| {
                                Preferences::change(cx, |preferences| {
                                    preferences.wallpaper = index;
                                });
                            })
                    })),
            )
            .child(
                group(environment).child(form_row(
                    "Notify me about new messages",
                    Toggle::new(
                        "notifies",
                        "Notify me about new messages",
                        preferences.notifies,
                    )
                    .on_change(|is_on, _, cx| {
                        Preferences::change(cx, |preferences| preferences.notifies = *is_on);
                    }),
                )),
            )
    }

    fn security_page(&self, environment: &Environment, cx: &mut Context<Self>) -> Div {
        let secondary = environment.secondary_label();
        let preferences = Preferences::of(cx);
        let line = || div().h(px(1.)).bg(theme::hairline(environment));
        let is_busy = self.working.is_some();
        let explained = |title: &'static str, text: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .py(px(8.))
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .text_color(secondary)
                        .child(text),
                )
        };
        let sign = |is_good: bool| {
            let (symbol, color) = if is_good {
                (theme::SHIELD, theme::green(environment))
            } else {
                (theme::WARNING, rgb(0xe8900c).into())
            };
            symbol.view().point_size(px(20.)).color(color)
        };
        let row = || div().flex().items_center().gap(px(12.));
        let has_others = self.devices.len() > 1;
        let verified = if self.security.is_verified {
            row().child(sign(true)).child(explained(
                "This device is verified",
                "Others can be sure that messages from here are from you.",
            ))
        } else {
            row()
                .child(sign(false))
                .child(explained(
                    "This device is not verified",
                    "Verify it with another device, or with your recovery key.",
                ))
                .when(has_others, |row| {
                    row.child(
                        Button::new("verify", "Verify…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Verify))),
                    )
                })
        };
        let recovery = match (&self.recovery_key, self.security.recovery) {
            (Some(key), _) => {
                let copied = key.clone();
                div()
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(explained(
                        "Your recovery key",
                        "Keep it somewhere safe, such as a password manager. It is the only way \
                         back to your messages if you lose all your devices.",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(10.))
                            .bg(environment.fill().opacity(0.7))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(theme::MONOSPACE)
                                    .text_size(px(12.))
                                    .child(key.clone()),
                            )
                            .child(
                                Button::new(
                                    "copy-key",
                                    if self.was_copied { "Copied" } else { "Copy" },
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copied.to_string(),
                                        ));
                                        this.was_copied = true;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
            }
            (None, RecoveryState::Enabled) => row().child(sign(true)).child(explained(
                "Message backup is on",
                "Your recovery key brings back your messages on a new device.",
            )),
            (None, RecoveryState::Incomplete) => {
                let view = cx.entity();
                div()
                    .child(row().child(sign(false)).child(explained(
                        "Enter your recovery key",
                        "It verifies this device and brings back your encrypted messages.",
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .pb(px(10.))
                            .child(on_return(
                                div().flex_1().child(
                                    TextField::new(
                                        "recovery-key",
                                        "Recovery key",
                                        self.entered_key.clone(),
                                    )
                                    .placeholder("EsTc …")
                                    .font_family(theme::MONOSPACE)
                                    .on_change(cx.listener(
                                        |this, key: &SharedString, _, cx| {
                                            this.entered_key = key.clone();
                                            cx.notify();
                                        },
                                    )),
                                ),
                                move |_, cx| view.update(cx, |this, cx| this.recover(cx)),
                            ))
                            .child(
                                Button::new("recover", "Continue")
                                    .button_style(ButtonStyle::GlassProminent)
                                    .disabled(is_busy || self.entered_key.trim().is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| this.recover(cx))),
                            ),
                    )
            }
            (None, RecoveryState::Unknown) => row()
                .child(dots("recovery", secondary))
                .child(explained("Message backup", "Looking at how it is set up.")),
            // Only a verified device may set it up for all others.
            (None, RecoveryState::Disabled) if !self.security.is_verified => {
                row().child(sign(false)).child(explained(
                    "Message backup is off",
                    "Verify this device to turn it on.",
                ))
            }
            (None, RecoveryState::Disabled) => row()
                .child(sign(false))
                .child(explained(
                    "Message backup is off",
                    "If you lose this device, you lose your encrypted messages.",
                ))
                .child(
                    Button::new("enable-recovery", "Turn On")
                        .button_style(ButtonStyle::GlassProminent)
                        .disabled(is_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.work(
                                this.account.clone().enable_recovery(),
                                |this, key, _| this.recovery_key = Some(key.into()),
                                cx,
                            );
                        })),
                ),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                group(environment)
                    .child(verified)
                    .child(line())
                    .child(recovery),
            )
            .child(
                group(environment).child(form_row(
                    "Let others see what I’ve read and when I type",
                    Toggle::new(
                        "shares-typing",
                        "Let others see what I’ve read and when I type",
                        preferences.shares_typing,
                    )
                    .on_change(|is_on, _, cx| {
                        Preferences::change(cx, |preferences| preferences.shares_typing = *is_on);
                    }),
                )),
            )
            .child(theme::heading("Where you’re signed in", environment).pl(px(4.)))
            .child(
                group(environment).children(self.devices.iter().enumerate().map(
                    |(index, device)| {
                        let seen = device.last_seen.map(theme::moment).unwrap_or_default();
                        let detail = if device.is_this {
                            "This device".to_owned()
                        } else {
                            format!("Last seen {seen}")
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(46.))
                            .when(index > 0, |row| {
                                row.border_t_1().border_color(theme::hairline(environment))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_height(px(16.))
                                    .child(div().truncate().child(device.name.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(secondary)
                                            .child(format!("{detail} · {}", device.id)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(if device.is_verified {
                                        theme::green(environment)
                                    } else {
                                        secondary
                                    })
                                    .child(if device.is_verified {
                                        "Verified"
                                    } else {
                                        "Not verified"
                                    }),
                            )
                    },
                )),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let pages = [Page::Profile, Page::Appearance, Page::Security];
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::Profile => self.profile_page(&environment, cx),
            Page::Appearance => self.appearance_page(&environment, cx),
            Page::Security => self.security_page(&environment, cx),
        };
        div()
            .flex()
            .flex_col()
            .h(px(520.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .pt(px(18.))
                    .px(px(22.))
                    .child(sheet_title("Settings"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .children(
                                self.working
                                    .is_some()
                                    .then(|| dots("working", environment.secondary_label())),
                            )
                            .child(
                                icon_button("close", "Close", Symbol::CLOSE, 28.)
                                    .label_color(environment.secondary_label())
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
                                    ),
                            ),
                    ),
            )
            .child(
                div().flex().flex_none().justify_center().py(px(12.)).child(
                    SegmentedPicker::new(
                        "settings-page",
                        ["Profile", "Appearance", "Privacy & Security"],
                        selected,
                    )
                    .on_change(cx.listener(
                        move |this, index: &usize, _, cx| {
                            this.page = pages[*index];
                            this.problem = None;
                            cx.notify();
                        },
                    )),
                ),
            )
            .child(
                div()
                    .id(("settings-scroll", selected))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(22.))
                    .pt(px(4.))
                    .pb(px(22.))
                    .children(self.problem.clone().map(|problem| {
                        div()
                            .pb(px(12.))
                            .text_size(px(12.))
                            .text_color(theme::red(&environment))
                            .child(problem)
                    }))
                    .child(page),
            )
    }
}
