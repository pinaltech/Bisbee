//! The window of someone who is signed in: conversations at the side, and one of them next to it.

use super::text_field::TextField;
use super::{
    app::{
        self, Cancel, Find, NewConversation, NextConversation, OpenSettings, PreviousConversation,
        ShowConversation, ToggleDetails, backdrop, logo,
    },
    conversation::{Conversation, ConversationEvent},
    inspector::{Inspector, InspectorEvent},
    new_chat::{Kind, NewChat, Outcome},
    pictures::{self, avatar, has_failed, picture},
    settings::{Page, Settings, SettingsEvent},
    settings_store::{Preferences, save_session},
    theme::{self, INSPECTOR_WIDTH, MARGIN, SIDEBAR_WIDTH},
    verify::{Closed, Verify},
    widgets::{dots, icon_button, sheet, sheet_title},
};
use crate::matrix::{
    self,
    account::{Account, News, RoomSummary, Security, Status},
    actions::save_download,
    profile::OwnProfile,
    timeline::Media,
};
use havasu_ui::{Glass, Menu, WindowButtons, gpui::*, prelude::*};
use matrix_sdk::{
    encryption::{recovery::RecoveryState, verification::VerificationRequest},
    ruma::{OwnedRoomId, OwnedUserId},
};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// How many conversations stay open in the background.
const KEPT: usize = 6;
const ROW_HEIGHT: Pixels = px(62.);
const FILTERS: [&str; 4] = ["All", "Unread", "People", "Groups"];

/// Told when the session is over.
pub struct SignedOut;

enum Sheet {
    New(Entity<NewChat>, #[allow(unused)] Subscription),
    Settings(Entity<Settings>, #[allow(unused)] Subscription),
    Verify(Entity<Verify>, #[allow(unused)] Subscription),
    Confirm {
        title: String,
        text: String,
        action: &'static str,
        kind: Confirmed,
    },
}

#[derive(Clone)]
enum Confirmed {
    Leave(OwnedRoomId),
    SignOut,
}

struct Toast {
    id: usize,
    text: String,
    is_problem: bool,
    file: Option<PathBuf>,
}

struct Kept {
    id: OwnedRoomId,
    view: Entity<Conversation>,
    _subscription: Subscription,
}

pub struct Chat {
    account: Account,
    profile: OwnProfile,
    rooms: Vec<Arc<RoomSummary>>,
    is_loaded: bool,
    status: Status,
    security: Security,
    search: SharedString,
    search_focus: FocusHandle,
    filter: usize,
    scroll: UniformListScrollHandle,
    selected: Option<OwnedRoomId>,
    /// The latest one is at the end.
    kept: Vec<Kept>,
    inspector: Option<(Entity<Inspector>, Subscription)>,
    shows_details: bool,
    sheet: Option<Sheet>,
    viewer: Option<Media>,
    menu: Option<(Arc<RoomSummary>, Point<Pixels>)>,
    toasts: Vec<Toast>,
    toast_count: usize,
    /// The invitation that is being answered.
    answering: Option<OwnedRoomId>,
    is_leaving: bool,
    focus: FocusHandle,
    _news: Task<()>,
    _subscriptions: [Subscription; 1],
}

impl EventEmitter<SignedOut> for Chat {}

impl Chat {
    pub fn new(account: Account, window: &mut Window, cx: &mut Context<Self>) -> Self {
        pictures::set_account(Some(account.clone()), cx);
        let mut feed = account.watch();
        let news = cx.spawn_in(window, async move |this, cx| {
            while let Some(news) = feed.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.receive(news, window, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let preferences = cx.observe_global::<Preferences>(|_, cx| cx.notify());
        let this = Self {
            profile: OwnProfile {
                name: account.user_id.localpart().to_owned(),
                avatar: None,
            },
            account,
            rooms: Vec::new(),
            is_loaded: false,
            status: Status::default(),
            security: Security::default(),
            search: SharedString::default(),
            search_focus: cx.focus_handle(),
            filter: 0,
            scroll: UniformListScrollHandle::new(),
            selected: None,
            kept: Vec::new(),
            inspector: None,
            shows_details: false,
            sheet: None,
            viewer: None,
            menu: None,
            toasts: Vec::new(),
            toast_count: 0,
            answering: None,
            is_leaving: false,
            focus,
            _news: news,
            _subscriptions: [preferences],
        };
        this.load_profile(cx);
        this
    }

    fn load_profile(&self, cx: &mut Context<Self>) {
        let loading = matrix::run(self.account.clone().load_profile());
        cx.spawn(async move |this, cx| match loading.await {
            Ok(profile) => {
                _ = this.update(cx, |this, cx| {
                    if let Some(Sheet::Settings(settings, _)) = &this.sheet {
                        settings.update(cx, |settings, cx| {
                            settings.set_profile(profile.clone(), cx);
                        });
                    }
                    this.profile = profile;
                    cx.notify();
                });
            }
            Err(error) => tracing::warn!("no profile: {error:#}"),
        })
        .detach();
    }

    fn receive(&mut self, news: News, window: &mut Window, cx: &mut Context<Self>) {
        match news {
            News::Status(status) => {
                // The profile may not have loaded while there was no connection.
                if status == Status::Online && self.status != Status::Online {
                    self.load_profile(cx);
                }
                self.status = status;
            }
            News::Rooms { rooms, is_loaded } => self.set_rooms(rooms, is_loaded, window, cx),
            News::Message { room, title, body } => {
                let is_seen = window.is_window_active() && self.selected.as_ref() == Some(&room);
                if !is_seen && Preferences::of(cx).notifies {
                    cx.show_system_notification(SystemNotification {
                        tag: room.to_string().into(),
                        title: title.into(),
                        body: body.into(),
                        actions: Vec::new(),
                    });
                }
            }
            News::Verification(request) => self.show_verification(request, None, cx),
            News::Security(security) => {
                self.security = security;
                if let Some(Sheet::Settings(settings, _)) = &self.sheet {
                    settings.update(cx, |settings, cx| settings.set_security(security, cx));
                }
            }
            News::Renewed(saved) => {
                self.account.saved = saved.clone();
                save_session(&saved, cx).detach();
            }
            News::SignedOut => self.finish(cx),
        }
        cx.notify();
    }

    fn set_rooms(
        &mut self,
        rooms: Vec<Arc<RoomSummary>>,
        is_loaded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rooms = rooms;
        self.is_loaded |= is_loaded;
        for kept in &self.kept {
            if let Some(room) = self.rooms.iter().find(|room| room.id == kept.id) {
                kept.view
                    .update(cx, |view, cx| view.set_summary(room.clone(), cx));
            }
        }
        // Rooms that were left are gone.
        let rooms = &self.rooms;
        self.kept
            .retain(|kept| rooms.iter().any(|room| room.id == kept.id));
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.room(&selected) {
            // An invitation that was accepted turns into a conversation.
            Some(room) if !room.is_invitation() && self.conversation().is_none() => {
                self.answering = None;
                self.select(selected, window, cx);
            }
            None if self.is_loaded && self.answering.as_ref() != Some(&selected) => {
                self.selected = None;
                self.inspector = None;
            }
            _ => {}
        }
    }

    fn room(&self, id: &OwnedRoomId) -> Option<&Arc<RoomSummary>> {
        self.rooms.iter().find(|room| room.id == *id)
    }

    fn conversation(&self) -> Option<&Entity<Conversation>> {
        let selected = self.selected.as_ref()?;
        let kept = self.kept.iter().find(|kept| kept.id == *selected)?;
        Some(&kept.view)
    }

    /// The rooms in the order in which they are listed.
    fn shown(&self) -> Vec<Arc<RoomSummary>> {
        let search = self.search.trim().to_lowercase();
        let mut shown: Vec<_> = self
            .rooms
            .iter()
            .filter(|room| {
                if !search.is_empty() {
                    let partner = room.partner.as_ref().filter(|_| room.is_direct);
                    return room.name.to_lowercase().contains(&search)
                        || partner.is_some_and(|id| id.as_str().contains(&search));
                }
                match self.filter {
                    // The one that is open stays, or it would disappear while it is read.
                    1 => {
                        room.unread > 0
                            || room.is_invitation()
                            || self.selected.as_ref() == Some(&room.id)
                    }
                    2 => room.is_direct,
                    3 => !room.is_direct,
                    _ => true,
                }
            })
            .cloned()
            .collect();
        // Within these groups, the order is that of the server.
        shown.sort_by_key(|room| (!room.is_invitation(), !room.is_favorite));
        shown
    }

    pub fn select(&mut self, id: OwnedRoomId, window: &mut Window, cx: &mut Context<Self>) {
        let is_same = self.selected.as_ref() == Some(&id);
        if !is_same && let Some(previous) = self.conversation() {
            previous
                .clone()
                .update(cx, |view, cx| view.set_visible(false, window, cx));
        }
        self.selected = Some(id.clone());
        cx.notify();
        let Some(room) = self.room(&id).cloned() else {
            // It was just joined, and comes with the next news.
            self.answering = Some(id);
            return;
        };
        if room.is_invitation() {
            self.inspector = None;
            return;
        }
        let view = match self.kept.iter().position(|kept| kept.id == id) {
            Some(index) => {
                let kept = self.kept.remove(index);
                let view = kept.view.clone();
                self.kept.push(kept);
                view.update(cx, |view, cx| view.set_visible(true, window, cx));
                view
            }
            None => {
                let account = self.account.clone();
                let view = cx.new(|cx| Conversation::new(account, room, window, cx));
                let subscription = cx.subscribe(&view, Self::handle_conversation);
                self.kept.push(Kept {
                    id,
                    view: view.clone(),
                    _subscription: subscription,
                });
                if self.kept.len() > KEPT
                    && let Some(index) = self.kept[..self.kept.len() - 1]
                        .iter()
                        .position(|kept| !kept.view.read(cx).has_draft())
                {
                    self.kept.remove(index);
                }
                view
            }
        };
        view.read(cx).focus.clone().focus(window, cx);
        if !is_same || self.inspector.is_none() {
            self.inspector = None;
            if self.shows_details {
                self.open_inspector(cx);
            }
        }
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        if shown.is_empty() {
            return;
        }
        let count = shown.len();
        let current = shown
            .iter()
            .position(|room| self.selected.as_ref() == Some(&room.id));
        let index = match (current, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        self.select(shown[index].id.clone(), window, cx);
    }

    fn handle_conversation(
        &mut self,
        _: Entity<Conversation>,
        event: &ConversationEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConversationEvent::Problem(problem) => self.say(problem.clone(), true, None, cx),
            ConversationEvent::Saved(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(format!("Saved “{name}”"), false, Some(path.clone()), cx);
            }
            ConversationEvent::View(media) => {
                self.viewer = Some(media.clone());
                cx.notify();
            }
            ConversationEvent::ToggleDetails => self.toggle_details(cx),
        }
    }

    fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.shows_details = !self.shows_details;
        if self.shows_details {
            self.open_inspector(cx);
        } else {
            self.inspector = None;
        }
        cx.notify();
    }

    fn open_inspector(&mut self, cx: &mut Context<Self>) {
        let Some(conversation) = self.conversation().cloned() else {
            return;
        };
        let account = self.account.clone();
        let inspector = cx.new(|cx| Inspector::new(account, conversation, cx));
        let subscription =
            cx.subscribe(
                &inspector,
                |this, _, event: &InspectorEvent, cx| match event {
                    InspectorEvent::Problem(problem) => this.say(problem.clone(), true, None, cx),
                    InspectorEvent::Leave(room) => this.ask_to_leave(room, cx),
                    InspectorEvent::Talk(user) => this.talk_to(user.clone(), cx),
                    InspectorEvent::Verify(user, name) => {
                        this.verify(user.clone(), name.clone(), cx);
                    }
                    InspectorEvent::Close => this.toggle_details(cx),
                },
            );
        self.inspector = Some((inspector, subscription));
        cx.notify();
    }

    fn talk_to(&mut self, user: OwnedUserId, cx: &mut Context<Self>) {
        let work = matrix::run(self.account.clone().talk_to(user));
        let Some(window) = cx.active_window() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = window.update(cx, |_, window, cx| {
                _ = this.update(cx, |this, cx| match result {
                    Ok(id) => this.select(id, window, cx),
                    Err(error) => this.say(matrix::explain(&error), true, None, cx),
                });
            });
        })
        .detach();
    }

    fn verify(&mut self, user: OwnedUserId, name: String, cx: &mut Context<Self>) {
        let work = matrix::run(self.account.clone().verify(user));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |this, cx| match result {
                Ok(request) => this.show_verification(request, Some(name), cx),
                Err(error) => this.say(matrix::explain(&error), true, None, cx),
            });
        })
        .detach();
    }

    fn show_verification(
        &mut self,
        request: VerificationRequest,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let user = request.other_user_id().to_owned();
        let name = name
            .or_else(|| {
                let room = self
                    .rooms
                    .iter()
                    .find(|room| room.is_direct && room.partner.as_ref() == Some(&user));
                Some(room?.name.clone())
            })
            .unwrap_or_else(|| user.to_string());
        let view = cx.new(|cx| Verify::new(self.account.clone(), request, name, cx));
        let subscription = cx.subscribe(&view, |this, _, _: &Closed, cx| {
            this.sheet = None;
            if let Some(conversation) = this.conversation().cloned() {
                conversation.update(cx, |conversation, cx| conversation.reload_details(cx));
            }
            cx.notify();
        });
        self.sheet = Some(Sheet::Verify(view, subscription));
        cx.notify();
    }

    fn ask_to_leave(&mut self, room: &RoomSummary, cx: &mut Context<Self>) {
        self.sheet = Some(Sheet::Confirm {
            title: if room.is_direct {
                format!("Leave the conversation with {}?", room.name)
            } else {
                format!("Leave {}?", room.name)
            },
            text: "You stop getting messages from here. To come back, you may need a new \
                   invitation."
                .into(),
            action: "Leave",
            kind: Confirmed::Leave(room.id.clone()),
        });
        cx.notify();
    }

    fn confirm(&mut self, kind: Confirmed, cx: &mut Context<Self>) {
        self.sheet = None;
        match kind {
            Confirmed::Leave(id) => {
                if self.selected.as_ref() == Some(&id) {
                    self.selected = None;
                    self.inspector = None;
                }
                self.perform(self.account.clone().leave(id), cx);
            }
            Confirmed::SignOut => self.sign_out(cx),
        }
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.is_leaving {
            return;
        }
        self.is_leaving = true;
        self.kept.clear();
        self.inspector = None;
        let work = matrix::run(self.account.clone().sign_out());
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                // The device may still be listed elsewhere, but nothing of it is left here.
                tracing::warn!("signing out: {error:#}");
            }
            _ = this.update(cx, |this, cx| this.finish(cx));
        })
        .detach();
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.kept.clear();
        self.inspector = None;
        self.sheet = None;
        pictures::set_account(None, cx);
        cx.emit(SignedOut);
    }

    fn perform(
        &self,
        work: impl Future<Output = anyhow::Result<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = matrix::run(work);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                _ = this.update(cx, |this, cx| {
                    this.answering = None;
                    this.say(matrix::explain(&error), true, None, cx);
                });
            }
        })
        .detach();
    }

    /// Shows a note for a while.
    fn say(
        &mut self,
        text: String,
        is_problem: bool,
        file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.toasts.retain(|toast| toast.text != text);
        self.toast_count += 1;
        let id = self.toast_count;
        self.toasts.push(Toast {
            id,
            text,
            is_problem,
            file,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            _ = this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show_new(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let view = cx.new(|cx| NewChat::new(account, kind, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, outcome: &Outcome, window, cx| {
                this.sheet = None;
                if let Outcome::Open(id) = outcome {
                    this.filter = 0;
                    this.search = SharedString::default();
                    this.select(id.clone(), window, cx);
                }
                cx.notify();
            });
        self.sheet = Some(Sheet::New(view, subscription));
        cx.notify();
    }

    fn show_settings(&mut self, page: Page, cx: &mut Context<Self>) {
        let (account, profile, security) =
            (self.account.clone(), self.profile.clone(), self.security);
        let view = cx.new(|cx| Settings::new(account, page, profile, security, cx));
        let subscription = cx.subscribe(&view, |this, _, event: &SettingsEvent, cx| {
            match event {
                SettingsEvent::Close => this.sheet = None,
                SettingsEvent::ProfileChanged => this.load_profile(cx),
                SettingsEvent::Verify => {
                    let user = this.account.user_id.clone();
                    this.verify(user, "your other device".into(), cx);
                }
                SettingsEvent::SignOut => {
                    let is_safe = this.security.recovery == RecoveryState::Enabled;
                    this.sheet = Some(Sheet::Confirm {
                        title: "Sign out?".into(),
                        text: if is_safe {
                            "You can bring your messages back with your recovery key.".into()
                        } else {
                            "Message backup isn’t set up. Unless you are signed in on another \
                             device, you lose access to your encrypted messages."
                                .into()
                        },
                        action: "Sign Out",
                        kind: Confirmed::SignOut,
                    });
                }
            }
            cx.notify();
        });
        self.sheet = Some(Sheet::Settings(view, subscription));
        cx.notify();
    }

    fn close_sheet(&mut self, cx: &mut Context<Self>) {
        match &self.sheet {
            // This has to tell the other side.
            Some(Sheet::Verify(view, _)) => view.clone().update(cx, |view, cx| view.close(cx)),
            _ => self.sheet = None,
        }
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.take().is_some() || self.menu.take().is_some() {
        } else if self.sheet.is_some() {
            self.close_sheet(cx);
        } else if let Some(conversation) = self.conversation().cloned()
            && conversation.update(cx, |conversation, cx| conversation.cancel(cx))
        {
        } else if !self.search.is_empty() {
            self.search = SharedString::default();
        }
        if self.sheet.is_none()
            && let Some(conversation) = self.conversation().cloned()
        {
            conversation.read(cx).focus.clone().focus(window, cx);
        }
        cx.notify();
    }

    // How it all looks.

    fn row(
        &self,
        room: &Arc<RoomSummary>,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_selected = self.selected.as_ref() == Some(&room.id);
        let (label, secondary) = if is_selected {
            (gpui::white(), gpui::white().opacity(0.8))
        } else {
            (environment.label(), environment.secondary_label())
        };
        let has_news = room.unread > 0 && !is_selected;
        let preview = match (&room.invitation, &room.preview) {
            (Some(inviter), _) => format!("{inviter} invited you"),
            (None, Some(preview)) => match &preview.sender {
                Some(sender) => format!("{sender}: {}", preview.text),
                None => preview.text.clone(),
            },
            (None, None) => String::new(),
        };
        let is_unsent = room
            .preview
            .as_ref()
            .is_some_and(|preview| preview.is_unsent);
        let hover = environment.fill().opacity(0.6);
        let badge = |text: String, color: Hsla, ink: Hsla| {
            div()
                .flex()
                .flex_none()
                .min_w(px(19.))
                .h(px(19.))
                .px(px(6.))
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(color)
                .text_color(ink)
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .child(text)
        };
        let accent = environment.accent;
        div().h(ROW_HEIGHT).px(px(8.)).pb(px(2.)).child(
            div()
                .id(SharedString::from(room.id.to_string()))
                .flex()
                .size_full()
                .items_center()
                .gap(px(10.))
                .px(px(9.))
                .rounded(px(14.))
                .cursor_pointer()
                .role(Role::ListItem)
                .aria_label(room.name.clone())
                .map(|row| {
                    if is_selected {
                        row.bg(accent)
                    } else {
                        row.hover(move |row| row.bg(hover))
                    }
                })
                .child(avatar(
                    room.partner
                        .as_ref()
                        .map_or(room.id.as_str(), |id| id.as_str()),
                    &room.name,
                    room.avatar.as_ref(),
                    42.,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .line_height(px(18.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_weight(if has_news {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::SEMIBOLD
                                        })
                                        .text_color(label)
                                        .child(room.name.clone()),
                                )
                                .when(room.is_muted, |line| {
                                    line.child(
                                        theme::BELL_OFF.view().point_size(px(10.)).color(secondary),
                                    )
                                })
                                .when(room.is_favorite, |line| {
                                    line.child(
                                        theme::STAR_FILLED
                                            .view()
                                            .point_size(px(9.))
                                            .color(secondary),
                                    )
                                })
                                .children(room.time.map(|time| {
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(secondary)
                                        .child(theme::moment(time))
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .line_height(px(18.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(if is_unsent && !is_selected {
                                            theme::red(environment)
                                        } else if has_news {
                                            label.opacity(0.85)
                                        } else {
                                            secondary
                                        })
                                        .child(preview),
                                )
                                .when(room.is_invitation() && !is_selected, |line| {
                                    line.child(badge("New".into(), accent, gpui::white()))
                                })
                                .when(has_news, |line| {
                                    let count = if room.unread > 99 {
                                        "99+".to_owned()
                                    } else {
                                        room.unread.to_string()
                                    };
                                    let count = if room.mentions > 0 && !room.is_direct {
                                        format!("@ {count}")
                                    } else {
                                        count
                                    };
                                    line.child(if room.is_muted {
                                        badge(count, environment.fill(), secondary)
                                    } else {
                                        badge(count, accent, gpui::white())
                                    })
                                }),
                        ),
                )
                .on_click(cx.listener({
                    let id = room.id.clone();
                    move |this, _, window, cx| this.select(id.clone(), window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let room = room.clone();
                        move |this, event: &MouseDownEvent, _, cx| {
                            this.menu = Some((room.clone(), event.position));
                            cx.notify();
                        }
                    }),
                ),
        )
    }

    fn sidebar(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let secondary = environment.secondary_label();
        let shown = self.shown();
        let note = |title: &'static str, text: &'static str| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .px(px(30.))
                .text_center()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(secondary)
                        .child(text),
                )
        };
        let list = if !shown.is_empty() {
            let count = shown.len();
            uniform_list(
                "rooms",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let environment = Environment::of(window, cx);
                    range
                        .map(|index| this.row(&shown[index], &environment, cx))
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element()
        } else if !self.is_loaded {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(dots("rooms-loading", secondary))
                .into_any_element()
        } else if !self.search.is_empty() {
            note("No Matches", "No conversation has this name.").into_any_element()
        } else if self.filter == 1 {
            note("All Caught Up", "You have read everything.").into_any_element()
        } else {
            note("No Conversations", "Start one with the button at the top.").into_any_element()
        };

        let needs_care = self.is_loaded
            && self.status == Status::Online
            && (self.security.recovery == RecoveryState::Incomplete
                || (!self.security.is_verified
                    && self.security.recovery != RecoveryState::Unknown));
        let care = needs_care.then(|| {
            div()
                .id("care")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .mx(px(10.))
                .mb(px(6.))
                .p(px(9.))
                .rounded(px(14.))
                .cursor_pointer()
                .role(Role::Button)
                .aria_label("Verify this device")
                .bg(hsla(0.1, 0.9, 0.5, 0.16))
                .child(
                    theme::SHIELD
                        .view()
                        .point_size(px(18.))
                        .color(rgb(0xe8900c)),
                )
                .child(
                    div()
                        .min_w_0()
                        .line_height(px(15.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Verify this device"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(secondary)
                                .child("To read your older messages"),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_settings(Page::Security, cx)))
        });

        let (status, color) = match self.status {
            Status::Online => ("Online", theme::green(environment)),
            Status::Connecting => ("Connecting…", secondary),
            Status::Offline => ("Offline", theme::red(environment)),
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .h(px(54.))
            .px(px(14.))
            .border_t_1()
            .border_color(theme::hairline(environment))
            .child(
                div()
                    .id("profile")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label("Profile")
                    .on_click(cx.listener(|this, _, _, cx| this.show_settings(Page::Profile, cx)))
                    .child(avatar(
                        self.account.user_id.as_str(),
                        &self.profile.name,
                        self.profile.avatar.as_ref(),
                        30.,
                        cx,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .line_height(px(15.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.profile.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(11.))
                                    .text_color(secondary)
                                    .child(div().size(px(6.)).rounded_full().bg(color))
                                    .child(status),
                            ),
                    ),
            )
            .child(
                icon_button("settings", "Settings", theme::GEAR, 32.)
                    .label_color(secondary)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.show_settings(Page::Appearance, cx)),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Toolbar::new("sidebar-toolbar")
                    .window_buttons(WindowButtons::ARE_LEADING)
                    .map(|toolbar| {
                        if WindowButtons::ARE_LEADING {
                            toolbar
                        } else {
                            toolbar.child(
                                div()
                                    .pl(px(6.))
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("Messages"),
                            )
                        }
                    })
                    .spacer()
                    .item(
                        Button::icon("compose", "New conversation", theme::COMPOSE).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.show_new(Kind::Message, window, cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(9.))
                    .px(px(12.))
                    .pb(px(9.))
                    .child(
                        TextField::new("search", "Search", self.search.clone())
                            .placeholder("Search")
                            .symbol(Symbol::SEARCH)
                            .control_size(ControlSize::Large)
                            .capsule()
                            .track_focus(&self.search_focus)
                            .on_change(cx.listener(|this, search: &SharedString, _, cx| {
                                this.search = search.clone();
                                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            })),
                    )
                    .child(div().flex().justify_center().child(
                        SegmentedPicker::new("filter", FILTERS, self.filter).on_change(
                            cx.listener(|this, filter: &usize, _, cx| {
                                this.filter = *filter;
                                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            }),
                        ),
                    )),
            )
            .child(list)
            .children(care)
            .child(footer)
            .glass_effect(
                "sidebar",
                Glass::regular(),
                GlassShape::RoundedRectangle(px(20.)),
            )
    }

    fn room_menu(
        &self,
        room: &Arc<RoomSummary>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity();
        let act = |action: fn(&mut Self, &Arc<RoomSummary>, &mut Context<Self>)| {
            let (view, room) = (view.clone(), room.clone());
            Some(move |_: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| action(this, &room, cx));
            })
        };
        let mut menu = Menu::at("room-menu", position);
        if room.is_invitation() {
            menu = menu
                .item(
                    "Accept",
                    false,
                    act(|this, room, cx| this.accept(room.id.clone(), cx)),
                )
                .item(
                    "Decline",
                    false,
                    act(|this, room, cx| this.confirm(Confirmed::Leave(room.id.clone()), cx)),
                );
        } else {
            menu = menu
                .item(
                    if room.is_favorite { "Unpin" } else { "Pin" },
                    false,
                    act(|this, room, cx| {
                        let account = this.account.clone();
                        this.perform(account.set_favorite(room.id.clone(), !room.is_favorite), cx);
                    }),
                )
                .item(
                    if room.is_muted { "Unmute" } else { "Mute" },
                    false,
                    act(|this, room, cx| {
                        let account = this.account.clone();
                        this.perform(account.set_muted(room.id.clone(), !room.is_muted), cx);
                    }),
                )
                .separator()
                .item(
                    "Leave…",
                    false,
                    act(|this, room, cx| this.ask_to_leave(room, cx)),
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

    fn accept(&mut self, id: OwnedRoomId, cx: &mut Context<Self>) {
        self.answering = Some(id.clone());
        self.selected = Some(id.clone());
        self.perform(self.account.clone().accept(id), cx);
        cx.notify();
    }

    fn invitation(
        &self,
        room: &Arc<RoomSummary>,
        inviter: &str,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let secondary = environment.secondary_label();
        let is_answering = self.answering.as_ref() == Some(&room.id);
        let (accepted, declined) = (room.id.clone(), room.id.clone());
        let tint = theme::background(environment).opacity(0.4);
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .pb(px(52.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .w(px(360.))
                    .p(px(30.))
                    .child(avatar(
                        room.partner
                            .as_ref()
                            .map_or(room.id.as_str(), |id| id.as_str()),
                        &room.name,
                        room.avatar.as_ref(),
                        80.,
                        cx,
                    ))
                    .child(div().h(px(4.)))
                    .child(
                        div()
                            .text_center()
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD)
                            .child(room.name.clone()),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(13.))
                            .text_color(secondary)
                            .child(if room.is_direct {
                                format!("{inviter} wants to talk to you.")
                            } else {
                                format!("{inviter} invited you to this group.")
                            }),
                    )
                    .children(room.topic.clone().map(|topic| {
                        div()
                            .text_center()
                            .text_size(px(12.))
                            .text_color(secondary)
                            .child(topic)
                    }))
                    .child(div().h(px(8.)))
                    .child(if is_answering {
                        div()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .child(dots("joining", secondary))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(
                                Button::new("decline", "Decline")
                                    .control_size(ControlSize::Large)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm(Confirmed::Leave(declined.clone()), cx);
                                    })),
                            )
                            .child(
                                Button::new("accept", "Accept")
                                    .control_size(ControlSize::Large)
                                    .button_style(ButtonStyle::GlassProminent)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.accept(accepted.clone(), cx);
                                    })),
                            )
                            .into_any_element()
                    })
                    .glass_effect(
                        "invitation",
                        Glass::regular().tint(tint),
                        GlassShape::RoundedRectangle(px(28.)),
                    ),
            )
    }

    fn welcome(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let secondary = environment.secondary_label();
        let is_new = self.is_loaded && self.rooms.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .pb(px(52.))
            .child(logo(72.))
            .child(
                div()
                    .pt(px(10.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(if is_new {
                        "Say Hello"
                    } else {
                        "No Conversation Selected"
                    }),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(secondary)
                    .child(if is_new {
                        "Write to someone, start a group, or join a public room."
                    } else {
                        "Choose one on the left, or start a new one."
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .pt(px(14.))
                    .child(
                        Button::new("welcome-message", "New Message")
                            .symbol(theme::COMPOSE)
                            .control_size(ControlSize::Large)
                            .button_style(ButtonStyle::GlassProminent)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_new(Kind::Message, window, cx);
                            })),
                    )
                    .child(
                        Button::new("welcome-group", "New Group")
                            .symbol(theme::PEOPLE)
                            .control_size(ControlSize::Large)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_new(Kind::Group, window, cx);
                            })),
                    )
                    .child(
                        Button::new("welcome-join", "Public Rooms")
                            .symbol(theme::GLOBE)
                            .control_size(ControlSize::Large)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_new(Kind::Join, window, cx);
                            })),
                    ),
            )
    }

    /// What is next to the sidebar when no conversation is.
    fn beside(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let invitation = self
            .selected
            .as_ref()
            .and_then(|id| self.room(id))
            .and_then(|room| Some((room.clone(), room.invitation.clone()?)));
        let pane = div().flex().flex_col().size_full().child(
            Toolbar::new("empty-toolbar")
                .spacer()
                .window_buttons(!WindowButtons::ARE_LEADING),
        );
        match invitation {
            Some((room, inviter)) => pane.child(self.invitation(&room, &inviter, environment, cx)),
            None if self.answering.is_some() || self.is_leaving => pane.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(dots("waiting", environment.secondary_label())),
            ),
            None => pane.child(self.welcome(environment, cx)),
        }
    }

    fn sheet_view(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let environment = Environment::of(window, cx);
        let (width, content) = match self.sheet.as_ref()? {
            Sheet::New(view, _) => (440., view.clone().into_any_element()),
            Sheet::Settings(view, _) => (560., view.clone().into_any_element()),
            Sheet::Verify(view, _) => (430., view.clone().into_any_element()),
            Sheet::Confirm {
                title,
                text,
                action,
                kind,
            } => {
                let kind = kind.clone();
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(22.))
                    .child(sheet_title(title.clone()))
                    .child(
                        div()
                            .line_height(px(18.))
                            .text_color(environment.secondary_label())
                            .child(text.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .pt(px(12.))
                            .child(
                                Button::new("cancel", "Cancel")
                                    .control_size(ControlSize::Large)
                                    .on_click(cx.listener(|this, _, _, cx| this.close_sheet(cx))),
                            )
                            .child(
                                Button::new("confirm", *action)
                                    .control_size(ControlSize::Large)
                                    .button_style(ButtonStyle::GlassProminent)
                                    .tint(rgb(0xe0383e))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm(kind.clone(), cx);
                                    })),
                            ),
                    );
                (380., content.into_any_element())
            }
        };
        let view = cx.entity();
        Some(
            sheet(
                "sheet",
                width,
                content,
                move |_, cx| view.update(cx, |this, cx| this.close_sheet(cx)),
                window,
                cx,
            )
            .into_any_element(),
        )
    }

    /// A picture that fills the window.
    fn viewer(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let media = self.viewer.clone()?;
        // Until all of it is there, the smaller one from the conversation will do.
        let image =
            picture(&media.source, None, cx).or_else(|| picture(&media.source, Some(800), cx));
        let has_failed = has_failed(&media.source, None, cx);
        let size = window.viewport_size();
        let saved = media.clone();
        Some(
            div()
                .id("viewer")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .bg(gpui::black().opacity(0.93))
                .text_color(gpui::white())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.viewer = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(56.))
                        .px(px(18.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(media.name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(
                                    icon_button(
                                        "save-picture",
                                        "Save to Downloads",
                                        theme::DOWNLOAD,
                                        34.,
                                    )
                                    .label_color(gpui::white())
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.save(saved.clone(), cx);
                                        },
                                    )),
                                )
                                .child(
                                    icon_button("close-viewer", "Close", Symbol::CLOSE, 34.)
                                        .label_color(gpui::white())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.viewer = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .px(px(28.))
                        .pb(px(28.))
                        .map(|area| match image {
                            Some(image) => area.child(
                                img(image)
                                    .w(size.width - px(56.))
                                    .h(size.height - px(84.))
                                    .object_fit(ObjectFit::ScaleDown),
                            ),
                            None if has_failed => area.child("Couldn’t load this picture"),
                            None => area.child(dots("viewing", gpui::white())),
                        }),
                )
                .into_any_element(),
        )
    }

    fn save(&mut self, media: Media, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let work = matrix::run(async move {
            let bytes = account.fetch(media.source, None).await?;
            save_download(media.name, bytes).await
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |this, cx| match result {
                Ok(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    this.say(format!("Saved “{name}”"), false, Some(path.clone()), cx);
                }
                Err(error) => this.say(matrix::explain(&error), true, None, cx),
            });
        })
        .detach();
    }

    fn toast_views(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tint = theme::background(environment).opacity(0.7);
        div()
            .absolute()
            .top(px(62.))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .children(self.toasts.iter().map(|toast| {
                let id = toast.id;
                div()
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .max_w(px(520.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .py(px(7.))
                    .text_size(px(12.5))
                    .line_height(px(17.))
                    .child(div().flex_none().child(if toast.is_problem {
                        theme::WARNING
                            .view()
                            .point_size(px(15.))
                            .color(theme::red(environment))
                    } else {
                        Symbol::CHECKMARK
                            .view()
                            .point_size(px(13.))
                            .color(theme::green(environment))
                    }))
                    .child(div().min_w_0().child(toast.text.clone()))
                    .children(toast.file.clone().map(|path| {
                        Button::new(("show", id), "Show")
                            .control_size(ControlSize::Small)
                            .on_click(move |_, _, cx| cx.reveal_path(&path))
                    }))
                    .child(
                        icon_button(("dismiss", id), "Dismiss", Symbol::CLOSE, 24.)
                            .label_color(environment.secondary_label())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toasts.retain(|toast| toast.id != id);
                                cx.notify();
                            })),
                    )
                    .glass_effect(
                        ("toast", id),
                        Glass::regular().tint(tint),
                        GlassShape::RoundedRectangle(px(19.)),
                    )
            }))
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let preferences = Preferences::of(cx);
        // What has the focus may be gone, and shortcuts should work all the same.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let main = match self.conversation().cloned() {
            Some(conversation) => {
                // In a small window, the details cover the conversation instead of squeezing it.
                let is_roomy = window.viewport_size().width
                    >= SIDEBAR_WIDTH + INSPECTOR_WIDTH + MARGIN * 2. + px(340.);
                let right = if self.inspector.is_some() && is_roomy {
                    INSPECTOR_WIDTH + MARGIN
                } else {
                    px(0.)
                };
                conversation.update(cx, |conversation, _| {
                    conversation.insets = (SIDEBAR_WIDTH + MARGIN, right);
                });
                conversation.clone().into_any_element()
            }
            None => div()
                .size_full()
                .pl(SIDEBAR_WIDTH + MARGIN)
                .child(self.beside(&environment, cx))
                .into_any_element(),
        };
        let menu = self
            .menu
            .clone()
            .map(|(room, position)| self.room_menu(&room, position, cx));
        let sheet = self.sheet_view(window, cx);
        let viewer = self.viewer(window, cx);
        let toasts = self.toast_views(&environment, cx);
        let sidebar = self.sidebar(&environment, cx);
        div()
            .id("chat")
            .key_context(app::CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .text_color(environment.label())
            .on_action(cx.listener(|this, _: &NewConversation, window, cx| {
                this.show_new(Kind::Message, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                this.sheet = None;
                this.viewer = None;
                this.search_focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.show_settings(Page::Profile, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDetails, _, cx| this.toggle_details(cx)))
            .on_action(cx.listener(|this, _: &NextConversation, window, cx| {
                this.step(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousConversation, window, cx| {
                this.step(false, window, cx);
            }))
            .on_action(cx.listener(|this, action: &ShowConversation, window, cx| {
                if let Some(room) = this.shown().get(action.0) {
                    this.select(room.id.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.cancel(window, cx)))
            .child(backdrop(preferences.wallpaper, &environment))
            .child(
                // It goes on behind the panels, which are glass after all.
                div().absolute().inset_0().child(main),
            )
            .child(
                div()
                    .absolute()
                    .top(MARGIN)
                    .bottom(MARGIN)
                    .left(MARGIN)
                    .w(SIDEBAR_WIDTH)
                    .occlude()
                    .child(sidebar),
            )
            .children(self.inspector.as_ref().map(|(inspector, _)| {
                div()
                    .absolute()
                    .top(MARGIN)
                    .bottom(MARGIN)
                    .right(MARGIN)
                    .w(INSPECTOR_WIDTH)
                    .child(inspector.clone())
            }))
            .children(menu)
            .child(toasts)
            .children(sheet)
            .children(viewer)
    }
}
