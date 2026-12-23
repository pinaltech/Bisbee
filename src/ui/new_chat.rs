//! Finding people and rooms to talk to.

use super::{
    pictures::avatar,
    theme,
    widgets::{dots, form_row, group, icon_button, on_return, sheet_title},
};
use crate::matrix::{
    self,
    account::Account,
    directory::{NewRoom, Profile, PublicRoom},
};
use havasu_ui::{gpui::*, prelude::*};
use matrix_sdk::ruma::OwnedRoomId;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Message,
    Group,
    Join,
}

/// What came of it.
pub enum Outcome {
    Open(OwnedRoomId),
    Cancelled,
}

pub struct NewChat {
    account: Account,
    kind: Kind,
    search: SharedString,
    people: Vec<Profile>,
    rooms: Vec<PublicRoom>,
    looking: Option<Task<()>>,
    chosen: Vec<Profile>,
    name: SharedString,
    topic: SharedString,
    is_public: bool,
    is_encrypted: bool,
    working: Option<Task<()>>,
    problem: Option<String>,
}

impl EventEmitter<Outcome> for NewChat {}

impl NewChat {
    pub fn new(account: Account, kind: Kind, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            account,
            kind,
            search: SharedString::default(),
            people: Vec::new(),
            rooms: Vec::new(),
            looking: None,
            chosen: Vec::new(),
            name: SharedString::default(),
            topic: SharedString::default(),
            is_public: false,
            is_encrypted: true,
            working: None,
            problem: None,
        };
        this.look(cx);
        this
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let search = self.search.trim().to_owned();
        let account = self.account.clone();
        let kind = self.kind;
        if kind != Kind::Join && search.is_empty() {
            self.people.clear();
            self.looking = None;
            return;
        }
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let result = if kind == Kind::Join {
                matrix::run(account.find_rooms(search))
                    .await
                    .map(|rooms| (Vec::new(), rooms))
            } else {
                matrix::run(account.find_people(search))
                    .await
                    .map(|people| (people, Vec::new()))
            };
            _ = this.update(cx, |this, cx| {
                this.looking = None;
                match result {
                    Ok((people, rooms)) => {
                        this.people = people;
                        this.rooms = rooms;
                        this.problem = None;
                    }
                    Err(error) => this.problem = Some(matrix::explain(&error)),
                }
                cx.notify();
            });
        }));
    }

    fn work(
        &mut self,
        work: impl Future<Output = anyhow::Result<OwnedRoomId>> + Send + 'static,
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
                    Ok(id) => cx.emit(Outcome::Open(id)),
                    Err(error) => this.problem = Some(matrix::explain(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn choose(&mut self, person: Profile, cx: &mut Context<Self>) {
        if self.kind == Kind::Message {
            self.work(self.account.clone().talk_to(person.id), cx);
            return;
        }
        match self.chosen.iter().position(|other| other.id == person.id) {
            Some(index) => _ = self.chosen.remove(index),
            None => self.chosen.push(person),
        }
        self.search = SharedString::default();
        self.people.clear();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.trim().to_owned();
        if name.is_empty() {
            self.problem = Some("Give the group a name.".into());
            cx.notify();
            return;
        }
        let new = NewRoom {
            name,
            topic: self.topic.trim().to_owned(),
            is_public: self.is_public,
            is_encrypted: self.is_encrypted && !self.is_public,
            people: self.chosen.iter().map(|person| person.id.clone()).collect(),
        };
        self.work(self.account.clone().create(new), cx);
    }

    /// Return takes the first of what was found.
    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.kind {
            Kind::Join if self.search.starts_with(['#', '!']) => self.join_address(cx),
            Kind::Join => {
                if let Some(room) = self.rooms.first() {
                    self.work(self.account.clone().join(room.id.to_string()), cx);
                }
            }
            Kind::Group if self.search.is_empty() => self.create(cx),
            Kind::Message | Kind::Group => {
                if let Some(person) = self.people.first().cloned() {
                    self.choose(person, cx);
                }
            }
        }
    }

    fn join_address(&mut self, cx: &mut Context<Self>) {
        self.work(self.account.clone().join(self.search.to_string()), cx);
    }

    fn row(
        id: ElementId,
        picture: AnyElement,
        name: String,
        detail: String,
        environment: &Environment,
    ) -> Stateful<Div> {
        let hover = environment.fill().opacity(0.7);
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(46.))
            .px(px(8.))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(16.))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(environment.secondary_label())
                            .child(detail),
                    ),
            )
    }

    fn results(&self, environment: &Environment, cx: &mut Context<Self>) -> AnyElement {
        let secondary = environment.secondary_label();
        let note = |text: String| {
            div()
                .flex()
                .flex_1()
                .w_full()
                .items_center()
                .justify_center()
                .py(px(30.))
                .px(px(30.))
                .text_center()
                .text_size(px(12.))
                .text_color(secondary)
                // Only text in a box of its own gets more than one line.
                .child(div().w_full().child(text))
                .into_any_element()
        };
        let list = div()
            .id("results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.kind == Kind::Join {
            if self.rooms.is_empty() && !self.search.starts_with(['#', '!']) {
                return note(if self.looking.is_some() {
                    "Looking…".into()
                } else {
                    "No public rooms were found. You can also enter an address, such as \
                     #bisbee:example.org."
                        .into()
                });
            }
            return list
                .when(self.search.starts_with(['#', '!']), |list| {
                    let address = self.search.to_string();
                    list.child(
                        Self::row(
                            "address".into(),
                            avatar(&address, &address[1..], None, 32., cx).into_any_element(),
                            address.clone(),
                            "Join this address".into(),
                            environment,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.join_address(cx))),
                    )
                })
                .children(self.rooms.iter().map(|room| {
                    let id = room.id.clone();
                    let mut detail = match room.members {
                        1 => "1 member".to_owned(),
                        count => format!("{count} members"),
                    };
                    if let Some(topic) = room.topic.as_ref().or(room.address.as_ref()) {
                        detail = format!("{detail} · {}", topic.replace('\n', " "));
                    }
                    Self::row(
                        SharedString::from(room.id.to_string()).into(),
                        avatar(room.id.as_str(), &room.name, room.avatar.as_ref(), 32., cx)
                            .into_any_element(),
                        room.name.clone(),
                        detail,
                        environment,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.work(this.account.clone().join(id.to_string()), cx);
                    }))
                }))
                .into_any_element();
        }
        if self.people.is_empty() {
            return note(if self.search.trim().is_empty() {
                match self.kind {
                    Kind::Group => "Add people by their name or address.".into(),
                    _ => format!(
                        "Search by name, or enter an address, such as @ada:{}.",
                        self.account.user_id.server_name()
                    ),
                }
            } else if self.looking.is_some() {
                "Looking…".into()
            } else {
                "Nobody was found. Try the full address.".into()
            });
        }
        list.children(self.people.iter().map(|person| {
            let is_chosen = self.chosen.iter().any(|other| other.id == person.id);
            let chosen = person.clone();
            Self::row(
                SharedString::from(person.id.to_string()).into(),
                avatar(
                    person.id.as_str(),
                    &person.name,
                    person.avatar.as_ref(),
                    32.,
                    cx,
                )
                .into_any_element(),
                person.name.clone(),
                person.id.to_string(),
                environment,
            )
            .when(is_chosen, |row| {
                row.child(
                    Symbol::CHECKMARK
                        .view()
                        .point_size(px(12.))
                        .color(environment.accent),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.choose(chosen.clone(), cx)))
        }))
        .into_any_element()
    }

    fn group_form(&self, environment: &Environment, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                TextField::new("name", "Name", self.name.clone())
                    .placeholder("Name of the group")
                    .control_size(ControlSize::Large)
                    .focused()
                    .on_change(cx.listener(|this, name: &SharedString, _, cx| {
                        this.name = name.clone();
                        this.problem = None;
                        cx.notify();
                    })),
            )
            .child(
                TextField::new("topic", "Topic", self.topic.clone())
                    .placeholder("What it’s about (optional)")
                    .control_size(ControlSize::Large)
                    .on_change(cx.listener(|this, topic: &SharedString, _, cx| {
                        this.topic = topic.clone();
                        cx.notify();
                    })),
            )
            .child(
                group(environment)
                    .child(form_row(
                        "Anyone can find and join it",
                        Toggle::new("public", "Anyone can find and join it", self.is_public)
                            .on_change(cx.listener(|this, is_on: &bool, _, cx| {
                                this.is_public = *is_on;
                                cx.notify();
                            })),
                    ))
                    .when(!self.is_public, |group| {
                        group.child(form_row(
                            "End-to-end encrypted",
                            Toggle::new("encrypted", "End-to-end encrypted", self.is_encrypted)
                                .on_change(cx.listener(|this, is_on: &bool, _, cx| {
                                    this.is_encrypted = *is_on;
                                    cx.notify();
                                })),
                        ))
                    }),
            )
            .when(!self.chosen.is_empty(), |form| {
                form.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(self.chosen.iter().map(|person| {
                            let removed = person.clone();
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .h(px(26.))
                                .pl(px(4.))
                                .rounded_full()
                                .bg(environment.accent.opacity(0.18))
                                .text_size(px(12.))
                                .child(avatar(
                                    person.id.as_str(),
                                    &person.name,
                                    person.avatar.as_ref(),
                                    18.,
                                    cx,
                                ))
                                .child(person.name.clone())
                                .child(
                                    icon_button(
                                        SharedString::from(format!("remove-{}", person.id)),
                                        "Remove",
                                        Symbol::CLOSE,
                                        22.,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.choose(removed.clone(), cx),
                                    )),
                                )
                        })),
                )
            })
    }
}

impl Render for NewChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let kinds = [Kind::Message, Kind::Group, Kind::Join];
        let selected = kinds
            .iter()
            .position(|kind| *kind == self.kind)
            .unwrap_or(0);
        let view = cx.entity();
        let search = TextField::new(("search", selected), "Search", self.search.clone())
            .placeholder(match self.kind {
                Kind::Message => "Name or address",
                Kind::Group => "Add people",
                Kind::Join => "Search public rooms, or enter an address",
            })
            .symbol(Symbol::SEARCH)
            .control_size(ControlSize::Large)
            .capsule()
            .on_change(cx.listener(|this, search: &SharedString, _, cx| {
                this.search = search.clone();
                this.problem = None;
                this.look(cx);
                cx.notify();
            }));
        let search = if self.kind == Kind::Group {
            search
        } else {
            search.focused()
        };
        let content = div()
            .flex()
            .flex_col()
            .h(px(if self.kind == Kind::Group { 560. } else { 480. }))
            .p(px(22.))
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(sheet_title("New Conversation"))
                    .children(
                        self.working
                            .is_some()
                            .then(|| dots("working", environment.secondary_label())),
                    ),
            )
            .child(
                div().flex().child(
                    SegmentedPicker::new("kind", ["Message", "Group", "Public Room"], selected)
                        .on_change(cx.listener(move |this, index: &usize, _, cx| {
                            this.kind = kinds[*index];
                            this.search = SharedString::default();
                            this.people.clear();
                            this.rooms.clear();
                            this.problem = None;
                            this.look(cx);
                            cx.notify();
                        })),
                ),
            )
            .when(self.kind == Kind::Group, |content| {
                content.child(self.group_form(&environment, cx))
            })
            .child(search)
            .child(self.results(&environment, cx))
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_size(px(12.))
                    .text_color(theme::red(&environment))
                    .child(problem)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("cancel", "Cancel")
                            .control_size(ControlSize::Large)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Outcome::Cancelled))),
                    )
                    .when(self.kind == Kind::Group, |buttons| {
                        buttons.child(
                            Button::new("create", "Create")
                                .control_size(ControlSize::Large)
                                .button_style(ButtonStyle::GlassProminent)
                                .disabled(self.working.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                        )
                    }),
            );
        on_return(content, move |_, cx| {
            view.update(cx, |this, cx| this.submit(cx));
        })
    }
}
