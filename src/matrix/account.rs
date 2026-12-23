//! A signed-in account: its connection, its rooms, and news about both.

use super::{Feed, session, session::Saved, timeline::describe, verification};
use anyhow::{Context as _, Result};
use futures_channel::mpsc::UnboundedSender;
use futures_util::{StreamExt as _, pin_mut};
use matrix_sdk::{
    Client, Room, RoomDisplayName, RoomState, SessionChange,
    deserialized_responses::RawAnySyncOrStrippedTimelineEvent,
    encryption::{VerificationState, recovery::RecoveryState, verification::VerificationRequest},
    notification_settings::RoomNotificationMode,
    ruma::{
        MilliSecondsSinceUnixEpoch, OwnedMxcUri, OwnedRoomId, OwnedUserId, RoomId,
        events::{AnySyncTimelineEvent, room::message::SyncRoomMessageEvent},
    },
    sync::Notification,
};
use matrix_sdk_ui::{
    eyeball_im::{Vector, VectorDiff},
    room_list_service::{
        RoomListItem, RoomListLoadingState,
        filters::{new_filter_all, new_filter_non_left, new_filter_not, new_filter_space},
    },
    sync_service::{State, SyncService},
    timeline::{LatestEventValue, LatestEventValueLocalState, RoomExt as _, TimelineDetails},
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Notify;

#[derive(Clone)]
pub struct Account {
    pub client: Client,
    pub sync: Arc<SyncService>,
    pub saved: Saved,
    pub user_id: OwnedUserId,
    /// Asks for all rooms to be looked at again, after a change that no event tells about.
    pub stale: Arc<Notify>,
}

/// How the connection to the server is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Connecting,
    Online,
    Offline,
}

/// The last thing that happened in a room.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// Who did it, if that has to be said.
    pub sender: Option<String>,
    pub text: String,
    pub is_unsent: bool,
}

/// What a list of rooms shows of one.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSummary {
    pub id: OwnedRoomId,
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
    pub topic: Option<String>,
    pub is_direct: bool,
    pub is_encrypted: bool,
    pub is_favorite: bool,
    pub is_muted: bool,
    /// Who sent the invitation, if it has yet to be answered.
    pub invitation: Option<String>,
    pub unread: u64,
    pub mentions: u64,
    pub members: u64,
    /// The other person in a direct conversation.
    pub partner: Option<OwnedUserId>,
    pub preview: Option<Preview>,
    pub time: Option<MilliSecondsSinceUnixEpoch>,
}

impl RoomSummary {
    pub fn is_invitation(&self) -> bool {
        self.invitation.is_some()
    }
}

/// How well encrypted messages are taken care of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Security {
    pub is_verified: bool,
    pub recovery: RecoveryState,
}

pub enum News {
    Status(Status),
    Rooms {
        rooms: Vec<Arc<RoomSummary>>,
        is_loaded: bool,
    },
    Message {
        room: OwnedRoomId,
        title: String,
        body: String,
    },
    Verification(VerificationRequest),
    Security(Security),
    /// The session has new tokens, which have to be kept.
    Renewed(Saved),
    /// The session was ended elsewhere.
    SignedOut,
}

impl Account {
    pub async fn open(client: Client, saved: Saved) -> Result<Self> {
        let user_id = client
            .user_id()
            .context("The session has no user")?
            .to_owned();
        let sync = SyncService::builder(client.clone())
            .with_offline_mode()
            .build()
            .await?;
        sync.start().await;
        client
            .send_queue()
            .respawn_tasks_for_rooms_with_unsent_requests()
            .await;
        Ok(Self {
            client,
            sync: Arc::new(sync),
            saved,
            user_id,
            stale: Arc::default(),
        })
    }

    pub fn room(&self, id: &RoomId) -> Result<Room> {
        self.client.get_room(id).context("This room is gone.")
    }

    pub fn watch(&self) -> Feed<News> {
        let this = self.clone();
        Feed::new(|sender| async move {
            verification::listen(&this.client, sender.clone());
            this.listen_to_notifications(sender.clone()).await;
            tokio::join!(
                this.watch_status(sender.clone()),
                this.watch_rooms(sender.clone()),
                this.watch_session(sender.clone()),
                this.watch_security(sender),
            );
        })
    }

    async fn watch_status(&self, sender: UnboundedSender<News>) {
        let mut states = self.sync.state();
        let mut state = states.get();
        loop {
            let status = match &state {
                State::Idle => Status::Connecting,
                State::Running => {
                    // Whatever couldn't be sent gets another chance.
                    self.client.send_queue().set_enabled(true).await;
                    Status::Online
                }
                State::Terminated | State::Offline => Status::Offline,
                State::Error(error) => {
                    tracing::warn!("sync failed: {error}");
                    Status::Offline
                }
            };
            _ = sender.unbounded_send(News::Status(status));
            if matches!(state, State::Error(_) | State::Terminated) {
                tokio::time::sleep(Duration::from_secs(3)).await;
                self.sync.start().await;
            }
            match states.next().await {
                Some(next) => state = next,
                None => return,
            }
        }
    }

    async fn watch_session(&self, sender: UnboundedSender<News>) {
        let mut changes = self.client.subscribe_to_session_changes();
        while let Ok(change) = changes.recv().await {
            let news = match change {
                SessionChange::UnknownToken(_) => News::SignedOut,
                SessionChange::TokensRefreshed => {
                    let Some(session) = self.client.matrix_auth().session() else {
                        continue;
                    };
                    News::Renewed(Saved {
                        session,
                        ..self.saved.clone()
                    })
                }
            };
            _ = sender.unbounded_send(news);
        }
    }

    async fn watch_security(&self, sender: UnboundedSender<News>) {
        let encryption = self.client.encryption();
        let mut verification = encryption.verification_state();
        let recovery = encryption.recovery().state_stream();
        pin_mut!(recovery);
        let mut security = Security {
            is_verified: verification.get() == VerificationState::Verified,
            recovery: encryption.recovery().state(),
        };
        loop {
            _ = sender.unbounded_send(News::Security(security));
            tokio::select! {
                Some(state) = verification.next() => {
                    security.is_verified = state == VerificationState::Verified;
                }
                Some(state) = recovery.next() => security.recovery = state,
                else => return,
            }
        }
    }

    async fn watch_rooms(&self, sender: UnboundedSender<News>) {
        let list = match self.sync.room_list_service().all_rooms().await {
            Ok(list) => list,
            Err(error) => {
                tracing::error!("no room list: {error}");
                return;
            }
        };
        let mut loading = list.loading_state();
        let mut is_loaded = !matches!(loading.get(), RoomListLoadingState::NotLoaded);
        let (changes, controller) = list.entries_with_dynamic_adapters(2000);
        controller.set_filter(Box::new(new_filter_all(vec![
            Box::new(new_filter_non_left()),
            Box::new(new_filter_not(Box::new(new_filter_space()))),
        ])));
        pin_mut!(changes);
        let mut rooms = Vector::<RoomListItem>::new();
        let mut summaries = HashMap::<OwnedRoomId, Arc<RoomSummary>>::new();
        loop {
            let mut changed = Vec::<RoomListItem>::new();
            tokio::select! {
                diffs = changes.next() => {
                    let Some(diffs) = diffs else { return };
                    for diff in diffs {
                        match &diff {
                            VectorDiff::Append { values } | VectorDiff::Reset { values } => {
                                changed.extend(values.iter().cloned());
                            }
                            VectorDiff::PushFront { value }
                            | VectorDiff::PushBack { value }
                            | VectorDiff::Insert { value, .. }
                            | VectorDiff::Set { value, .. } => changed.push(value.clone()),
                            _ => {}
                        }
                        diff.apply(&mut rooms);
                    }
                }
                Some(state) = loading.next() => {
                    is_loaded = !matches!(state, RoomListLoadingState::NotLoaded);
                }
                () = self.stale.notified() => changed.extend(rooms.iter().cloned()),
            }
            for room in changed {
                let summary = Arc::new(summarize(&room).await);
                summaries.insert(room.room_id().to_owned(), summary);
            }
            let rooms = rooms
                .iter()
                .filter_map(|room| summaries.get(room.room_id()).cloned())
                .collect();
            if sender
                .unbounded_send(News::Rooms { rooms, is_loaded })
                .is_err()
            {
                return;
            }
        }
    }

    async fn listen_to_notifications(&self, sender: UnboundedSender<News>) {
        self.client
            .register_notification_handler(move |notification: Notification, room: Room, _| {
                let sender = sender.clone();
                async move {
                    let RawAnySyncOrStrippedTimelineEvent::Sync(event) = notification.event else {
                        return;
                    };
                    let Ok(AnySyncTimelineEvent::MessageLike(event)) = event.deserialize() else {
                        return;
                    };
                    let name = member_name(&room, event.sender()).await;
                    let text = match event {
                        matrix_sdk::ruma::events::AnySyncMessageLikeEvent::RoomMessage(
                            SyncRoomMessageEvent::Original(event),
                        ) => event.content.body().to_owned(),
                        _ => "Sent a message".to_owned(),
                    };
                    let title = room_name(&room).await;
                    let body = if title == name {
                        text
                    } else {
                        format!("{name}: {text}")
                    };
                    _ = sender.unbounded_send(News::Message {
                        room: room.room_id().to_owned(),
                        title,
                        body,
                    });
                }
            })
            .await;
    }

    /// Ends the session, and deletes what was kept.
    pub async fn sign_out(self) -> Result<()> {
        self.sync.stop().await;
        let result = self.client.logout().await;
        let saved = self.saved.clone();
        drop(self);
        session::forget(&saved);
        Ok(result?)
    }
}

pub async fn room_name(room: &Room) -> String {
    match room.display_name().await {
        Ok(
            RoomDisplayName::Named(name)
            | RoomDisplayName::Aliased(name)
            | RoomDisplayName::Calculated(name),
        ) => name,
        Ok(RoomDisplayName::EmptyWas(name)) => format!("{name} (left)"),
        Ok(RoomDisplayName::Empty) => "Empty room".to_owned(),
        Err(_) => room.room_id().to_string(),
    }
}

pub async fn member_name(room: &Room, id: &matrix_sdk::ruma::UserId) -> String {
    match room.get_member_no_sync(id).await {
        Ok(Some(member)) => member.name().to_owned(),
        _ => id.localpart().to_owned(),
    }
}

async fn summarize(room: &Room) -> RoomSummary {
    let is_direct = room.is_dm();
    let partner = room
        .direct_targets()
        .into_iter()
        .find_map(|target| target.into_user_id())
        .filter(|_| is_direct);
    let avatar = match room.avatar_url() {
        Some(avatar) => Some(avatar),
        // A conversation between two looks like the other one, unless it has a name of its own.
        None if is_direct || (room.name().is_none() && room.active_members_count() == 2) => room
            .heroes()
            .await
            .into_iter()
            .next()
            .and_then(|hero| hero.avatar_url),
        None => None,
    };

    let ready_name = |profile: TimelineDetails<matrix_sdk_ui::timeline::Profile>| match profile {
        TimelineDetails::Ready(profile) => profile.display_name,
        _ => None,
    };
    let mut time = None;
    let mut inviter = None;
    let preview = match room.latest_event().await {
        LatestEventValue::None => None,
        LatestEventValue::Remote {
            timestamp,
            sender,
            is_own,
            profile,
            content,
        } => {
            time = Some(timestamp);
            let name = ready_name(profile).unwrap_or_else(|| sender.localpart().to_owned());
            let (text, says_who) = describe(&content, &name);
            Some(Preview {
                sender: if says_who || (is_direct && !is_own) {
                    None
                } else if is_own {
                    Some("You".to_owned())
                } else {
                    Some(name)
                },
                text,
                is_unsent: false,
            })
        }
        LatestEventValue::RemoteInvite {
            inviter: id,
            inviter_profile,
        } => {
            inviter = ready_name(inviter_profile).or(id.map(|id| id.localpart().to_owned()));
            None
        }
        LatestEventValue::Local {
            timestamp,
            content,
            state,
            ..
        } => {
            time = Some(timestamp);
            let (text, says_who) = describe(&content, "You");
            Some(Preview {
                sender: (!says_who).then(|| "You".to_owned()),
                text,
                is_unsent: matches!(state, LatestEventValueLocalState::CannotBeSent),
            })
        }
    };
    let invitation =
        (room.state() == RoomState::Invited).then(|| inviter.unwrap_or_else(|| "Someone".into()));
    let is_muted = room.cached_user_defined_notification_mode() == Some(RoomNotificationMode::Mute);
    RoomSummary {
        id: room.room_id().to_owned(),
        name: room_name(room).await,
        avatar,
        topic: room.topic().filter(|topic| !topic.trim().is_empty()),
        is_direct,
        is_encrypted: room.encryption_state().is_encrypted(),
        is_favorite: room.is_favourite(),
        is_muted,
        invitation,
        unread: room
            .num_unread_messages()
            .max(u64::from(room.is_marked_unread())),
        mentions: room.num_unread_mentions(),
        members: room.joined_members_count(),
        partner,
        preview,
        time,
    }
}
