//! What there is to know about a room, and who is in it.

use super::{
    conversation::Conversation,
    pictures::avatar,
    theme,
    widgets::{dots, group, icon_button, on_return},
};
use crate::matrix::{
    self,
    account::{Account, RoomSummary},
    actions::{Details, Member},
    directory::Profile,
};
use havasu_ui::{Glass, Menu, gpui::*, prelude::*};
use matrix_sdk::ruma::OwnedUserId;
use std::{sync::Arc, time::Duration};

pub enum InspectorEvent {
    Problem(String),
    Leave(Arc<RoomSummary>),
    Talk(OwnedUserId),
    Verify(OwnedUserId, String),
    Close,
}

impl EventEmitter<InspectorEvent> for Inspector {}

/// What is being edited.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Name,
    Topic,
}

pub struct Inspector {
    account: Account,
    conversation: Entity<Conversation>,
    editing: Option<(Part, SharedString)>,
    is_inviting: bool,
    search: SharedString,
    found: Vec<Profile>,
    looking: Option<Task<()>>,
    menu: Option<(Member, Point<Pixels>)>,
    _observation: Subscription,
}

impl Inspector {
    pub fn new(
        account: Account,
        conversation: Entity<Conversation>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observation = cx.observe(&conversation, |_, _, cx| cx.notify());
        Self {
            account,
            conversation,
            editing: None,
            is_inviting: false,
            search: SharedString::default(),
            found: Vec::new(),
            looking: None,
            menu: None,
            _observation: observation,
        }
    }

    fn perform(
        &self,
        work: impl Future<Output = anyhow::Result<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = matrix::run(work);
        let conversation = self.conversation.clone();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |_, cx| {
                if let Err(error) = result {
                    cx.emit(InspectorEvent::Problem(matrix::explain(&error)));
                }
                conversation.update(cx, |conversation, cx| conversation.reload_details(cx));
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((part, text)) = self.editing.take() else {
            return;
        };
        let room = self.conversation.read(cx).summary.clone();
        let (account, text) = (self.account.clone(), text.trim().to_owned());
        match part {
            Part::Name if !text.is_empty() && text != room.name => {
                self.perform(account.rename(room.id.clone(), text), cx);
            }
            Part::Topic if Some(&text) != room.topic.as_ref() => {
                self.perform(account.set_topic(room.id.clone(), text), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let search = self.search.trim().to_owned();
        if search.is_empty() {
            self.found.clear();
            self.looking = None;
            return;
        }
        let account = self.account.clone();
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let result = matrix::run(account.find_people(search)).await;
            _ = this.update(cx, |this, cx| {
                this.looking = None;
                this.found = result.unwrap_or_default();
                cx.notify();
            });
        }));
    }

    fn invite(&mut self, person: &Profile, cx: &mut Context<Self>) {
        let id = self.conversation.read(cx).summary.id.clone();
        self.perform(self.account.clone().invite(id, person.id.clone()), cx);
        self.is_inviting = false;
        self.search = SharedString::default();
        self.found.clear();
        cx.notify();
    }

    fn person(
        id: ElementId,
        address: &OwnedUserId,
        name: &str,
        picture: Option<&matrix_sdk::ruma::OwnedMxcUri>,
        note: Option<&'static str>,
        environment: &Environment,
        cx: &mut App,
    ) -> Stateful<Div> {
        let hover = environment.fill().opacity(0.7);
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .h(px(40.))
            .px(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .child(avatar(address.as_str(), name, picture, 28., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(15.))
                    .child(div().truncate().text_size(px(12.5)).child(name.to_owned()))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(environment.secondary_label())
                            .child(address.to_string()),
                    ),
            )
            .children(note.map(|note| {
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(environment.secondary_label())
                    .child(note)
            }))
    }

    /// Text that turns into a field.
    fn editable(
        &self,
        part: Part,
        shown: AnyElement,
        text: String,
        can_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity();
        match &self.editing {
            Some((editing, value)) if *editing == part => on_return(
                div().w_full().child(
                    TextField::new(
                        ("edit", part as usize),
                        match part {
                            Part::Name => "Name",
                            Part::Topic => "Topic",
                        },
                        value.clone(),
                    )
                    .placeholder(match part {
                        Part::Name => "Name",
                        Part::Topic => "What it’s about",
                    })
                    .focused()
                    .on_change(cx.listener(
                        move |this, text: &SharedString, _, cx| {
                            this.editing = Some((part, text.clone()));
                            cx.notify();
                        },
                    )),
                ),
                move |_, cx| view.update(cx, |this, cx| this.save(cx)),
            )
            .into_any_element(),
            _ => div()
                .id(("editable", part as usize))
                .max_w_full()
                .child(shown)
                .when(can_edit, |shown| {
                    shown
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.editing = Some((part, text.clone().into()));
                            cx.notify();
                        }))
                })
                .into_any_element(),
        }
    }

    fn quick_actions(
        &self,
        room: &Arc<RoomSummary>,
        details: &Details,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let secondary = environment.secondary_label();
        let action = |button: Button, title: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(5.))
                .w(px(56.))
                .child(
                    button
                        .border_shape(ButtonBorderShape::Circle)
                        .frame(px(38.), px(38.))
                        .symbol_font(px(16.), FontWeight::NORMAL),
                )
                .child(div().text_size(px(10.5)).text_color(secondary).child(title))
        };
        let muted = room.clone();
        let favorite = room.clone();
        let left = room.clone();
        div()
            .flex()
            .justify_center()
            .child(action(
                Button::icon(
                    "mute",
                    "Mute",
                    if room.is_muted {
                        theme::BELL_OFF
                    } else {
                        theme::BELL
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let account = this.account.clone();
                    this.perform(account.set_muted(muted.id.clone(), !muted.is_muted), cx);
                })),
                if room.is_muted { "Unmute" } else { "Mute" },
            ))
            .child(action(
                Button::icon(
                    "favorite",
                    "Favorite",
                    if room.is_favorite {
                        theme::STAR_FILLED
                    } else {
                        theme::STAR
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let account = this.account.clone();
                    this.perform(
                        account.set_favorite(favorite.id.clone(), !favorite.is_favorite),
                        cx,
                    );
                })),
                if room.is_favorite { "Unpin" } else { "Pin" },
            ))
            .when(details.can_invite && !room.is_direct, |actions| {
                actions.child(action(
                    Button::icon("invite", "Invite", theme::PERSON_ADD).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.is_inviting = !this.is_inviting;
                            this.search = SharedString::default();
                            this.found.clear();
                            cx.notify();
                        },
                    )),
                    "Invite",
                ))
            })
            .when_some(
                room.partner.clone().filter(|user| {
                    room.is_direct && room.is_encrypted && !details.is_verified(user)
                }),
                |actions, partner| {
                    let name = room.name.clone();
                    actions.child(action(
                        Button::icon("verify", "Verify", theme::SHIELD).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.emit(InspectorEvent::Verify(partner.clone(), name.clone()));
                            },
                        )),
                        "Verify",
                    ))
                },
            )
            .child(action(
                Button::icon("leave", "Leave", theme::LEAVE)
                    .label_color(theme::red(environment))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(InspectorEvent::Leave(left.clone()));
                    })),
                "Leave",
            ))
    }

    fn member_menu(
        &self,
        member: Member,
        position: Point<Pixels>,
        can_remove: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_me = member.id == self.account.user_id;
        let mut menu = Menu::at("member-menu", position);
        if !is_me {
            let (view, id) = (cx.entity(), member.id.clone());
            menu = menu.item(
                "Send Message",
                false,
                Some(move |_: &mut Window, cx: &mut App| {
                    view.update(cx, |_, cx| cx.emit(InspectorEvent::Talk(id.clone())));
                }),
            );
            let (view, id, name) = (cx.entity(), member.id.clone(), member.name.clone());
            menu = menu.item(
                "Verify…",
                false,
                Some(move |_: &mut Window, cx: &mut App| {
                    view.update(cx, |_, cx| {
                        cx.emit(InspectorEvent::Verify(id.clone(), name.clone()));
                    });
                }),
            );
        }
        let id = member.id.to_string();
        menu = menu.item(
            "Copy Address",
            false,
            Some(move |_: &mut Window, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            }),
        );
        if !is_me && can_remove {
            let (view, id) = (cx.entity(), member.id.clone());
            menu = menu.separator().item(
                "Remove from Group",
                false,
                Some(move |_: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        let room = this.conversation.read(cx).summary.id.clone();
                        this.perform(this.account.clone().remove(room, id.clone()), cx);
                    });
                }),
            );
        }
        let view = cx.entity();
        menu.on_dismiss(move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        })
    }
}

impl Render for Inspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let secondary = environment.secondary_label();
        let conversation = self.conversation.read(cx);
        let (room, details) = (conversation.summary.clone(), conversation.details.clone());
        let can_edit = details.can_rename && !room.is_direct;

        let name = div()
            .text_center()
            .text_size(px(17.))
            .line_height(px(22.))
            .font_weight(FontWeight::BOLD)
            .child(room.name.clone())
            .into_any_element();
        let topic = div()
            .text_center()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(secondary)
            .child(match (&room.topic, &room.partner) {
                (Some(topic), _) => topic.clone(),
                (None, Some(partner)) if room.is_direct => partner.to_string(),
                (None, _) if can_edit => "Add a topic".into(),
                (None, _) => "Group".into(),
            })
            .into_any_element();

        let info_row = |symbol: Symbol, title: String, text: Option<&'static str>| {
            div()
                .flex()
                .gap(px(10.))
                .py(px(8.))
                .text_size(px(12.))
                .line_height(px(16.))
                .child(
                    div()
                        .flex_none()
                        .pt(px(1.))
                        .child(symbol.view().point_size(px(14.)).color(secondary)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(title))
                        .children(text.map(|text| {
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(secondary)
                                .child(text)
                        })),
                )
        };
        let is_verified = room.is_direct
            && room
                .partner
                .as_ref()
                .is_some_and(|partner| details.is_verified(partner));
        let info = group(&environment)
            .child(if room.is_encrypted && is_verified {
                info_row(
                    theme::SHIELD,
                    "Encrypted and verified".into(),
                    Some("You have compared emojis with each other."),
                )
            } else if room.is_encrypted {
                info_row(
                    theme::LOCK,
                    "End-to-end encrypted".into(),
                    Some("Only the people in here can read it."),
                )
            } else {
                info_row(
                    theme::GLOBE,
                    "Not encrypted".into(),
                    Some("The servers of its members can read it."),
                )
            })
            .children(details.address.clone().map(|address| {
                let copied = address.clone();
                info_row(Symbol::SHARE, address, None).child(
                    Button::new("copy-address", "Copy")
                        .control_size(ControlSize::Small)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        }),
                )
            }));

        let view = cx.entity();
        let invitation = self.is_inviting.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(on_return(
                    div().child(
                        TextField::new("invite-search", "Invite", self.search.clone())
                            .placeholder("Name or address")
                            .symbol(Symbol::SEARCH)
                            .capsule()
                            .focused()
                            .on_change(cx.listener(|this, search: &SharedString, _, cx| {
                                this.search = search.clone();
                                this.look(cx);
                                cx.notify();
                            })),
                    ),
                    move |_, cx| {
                        view.update(cx, |this, cx| {
                            if let Some(person) = this.found.first().cloned() {
                                this.invite(&person, cx);
                            }
                        });
                    },
                ))
                .when(self.looking.is_some(), |list| {
                    list.child(
                        div()
                            .flex()
                            .justify_center()
                            .child(dots("looking", secondary)),
                    )
                })
                .children(
                    self.found
                        .iter()
                        .take(5)
                        .enumerate()
                        .map(|(index, person)| {
                            let is_there =
                                details.members.iter().any(|member| member.id == person.id);
                            let invited = person.clone();
                            Self::person(
                                ("found", index).into(),
                                &person.id,
                                &person.name,
                                person.avatar.as_ref(),
                                is_there.then_some("Is here"),
                                &environment,
                                cx,
                            )
                            .when(!is_there, |row| {
                                row.on_click(
                                    cx.listener(move |this, _, _, cx| this.invite(&invited, cx)),
                                )
                            })
                        }),
                )
        });

        let members = details.members.iter().enumerate().map(|(index, member)| {
            let shown = member.clone();
            Self::person(
                ("member", index).into(),
                &member.id,
                &member.name,
                member.avatar.as_ref(),
                if member.is_invited {
                    Some("Invited")
                } else {
                    member.role
                },
                &environment,
                cx,
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.menu = Some((shown.clone(), event.position()));
                cx.notify();
            }))
        });
        let members: Vec<_> = members.collect();

        let menu = self
            .menu
            .clone()
            .map(|(member, position)| self.member_menu(member, position, details.can_remove, cx));

        let tint = theme::background(&environment).opacity(
            if self.conversation.read(cx).insets.1 > px(0.) {
                0.35
            } else {
                0.8
            },
        );
        div()
            .id("inspector")
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .text_size(px(13.))
            .child(
                div().absolute().top(px(10.)).right(px(10.)).child(
                    icon_button("close-details", "Close", Symbol::CLOSE, 26.)
                        .label_color(secondary)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(InspectorEvent::Close))),
                ),
            )
            .child(
                div()
                    .id("inspector-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pt(px(26.))
                    .pb(px(12.))
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .px(px(8.))
                            .child(avatar(
                                room.partner
                                    .as_ref()
                                    .map_or(room.id.as_str(), |id| id.as_str()),
                                &room.name,
                                room.avatar.as_ref(),
                                76.,
                                cx,
                            ))
                            .child(div().h(px(2.)))
                            .child(self.editable(Part::Name, name, room.name.clone(), can_edit, cx))
                            .child(self.editable(
                                Part::Topic,
                                topic,
                                room.topic.clone().unwrap_or_default(),
                                can_edit,
                                cx,
                            )),
                    )
                    .child(self.quick_actions(&room, &details, &environment, cx))
                    .child(info.flex_none())
                    .children(invitation)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                theme::heading(
                                    match details.members.len() {
                                        0 => "Members".to_owned(),
                                        1 => "1 Member".to_owned(),
                                        count => format!("{count} Members"),
                                    },
                                    &environment,
                                )
                                .px(px(8.))
                                .pb(px(4.)),
                            )
                            .children(members),
                    ),
            )
            .children(menu)
            .glass_effect(
                "inspector-glass",
                Glass::regular().tint(tint),
                GlassShape::RoundedRectangle(px(20.)),
            )
    }
}
