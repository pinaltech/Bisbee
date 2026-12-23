//! The messages of a room.

use super::{
    Feed,
    account::{Account, member_name},
    rich::Rich,
};
use anyhow::Result;
use futures_channel::mpsc::UnboundedSender;
use futures_util::{StreamExt as _, pin_mut};
use matrix_sdk::{
    Room,
    event_cache::PaginationStatus,
    ruma::{
        MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedMxcUri, OwnedRoomId, OwnedUserId, UInt,
        events::{
            StateEventContentChange,
            room::{MediaSource, message::MessageType},
        },
    },
};
use matrix_sdk_ui::{
    eyeball_im::VectorDiff,
    timeline::{
        AnyOtherStateEventContentChange, EventSendState, EventTimelineItem, MembershipChange,
        MsgLikeKind, RoomExt as _, Timeline, TimelineDetails, TimelineEventItemId, TimelineItem,
        TimelineItemContent, TimelineItemKind, TimelineReadReceiptTracking, VirtualTimelineItem,
    },
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

/// A line of a conversation.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Stays the same while the entry changes.
    pub key: String,
    pub kind: EntryKind,
}

#[derive(Clone, Debug)]
pub enum EntryKind {
    Message(Box<Message>),
    /// Something that happened to the room.
    Event(String),
    Day(MilliSecondsSinceUnixEpoch),
    /// Everything below has not been read yet.
    NewMessages,
    Start,
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: OwnedUserId,
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: TimelineEventItemId,
    pub event_id: Option<OwnedEventId>,
    pub sender: Person,
    pub is_own: bool,
    pub time: MilliSecondsSinceUnixEpoch,
    pub body: Body,
    pub reply: Option<Quote>,
    pub reactions: Vec<Reaction>,
    pub delivery: Delivery,
    pub is_edited: bool,
    pub is_editable: bool,
    pub can_be_replied_to: bool,
    pub mentions_me: bool,
    /// Who has read up to here, without us.
    pub readers: Vec<Person>,
}

impl Message {
    /// What can be copied.
    pub fn text(&self) -> Option<String> {
        match &self.body {
            Body::Text { plain, .. } => Some(plain.clone()),
            Body::Emote(rich) | Body::Notice(rich) => Some(rich.plain()),
            Body::Picture { caption, .. } | Body::File { caption, .. } => {
                caption.as_ref().map(Rich::plain)
            }
            Body::Deleted | Body::Locked | Body::Unsupported(_) => None,
        }
    }

    pub fn media(&self) -> Option<&Media> {
        match &self.body {
            Body::Picture { media, .. } | Body::File { media, .. } => Some(media),
            _ => None,
        }
    }

    /// What it says, on a single line.
    pub fn summary(&self) -> String {
        let text = self.text().or_else(|| Some(self.media()?.name.clone()));
        text.unwrap_or_default().replace('\n', " ")
    }
}

#[derive(Clone, Debug)]
pub enum Body {
    Text {
        plain: String,
        rich: Rich,
        /// Nothing but a few emojis, which can be larger.
        is_jumbo: bool,
    },
    Emote(Rich),
    Notice(Rich),
    Picture {
        media: Media,
        /// In pixels.
        size: Option<(u32, u32)>,
        caption: Option<Rich>,
    },
    File {
        media: Media,
        kind: FileKind,
        caption: Option<Rich>,
    },
    Deleted,
    /// The keys to read it are missing.
    Locked,
    Unsupported(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Video,
    Audio,
    Document,
}

#[derive(Clone, Debug)]
pub struct Media {
    pub source: MediaSource,
    pub name: String,
    /// In bytes.
    pub length: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Quote {
    pub event_id: OwnedEventId,
    /// Who wrote it and what it says, once that is known.
    pub content: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub key: String,
    pub is_mine: bool,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sending,
    Sent,
    Failed,
}

pub enum Change {
    /// These entries replace the ones in the range.
    Entries(Range<usize>, Vec<Arc<Entry>>),
    Typing(Vec<String>),
    /// Whether older messages are being loaded, and whether there are none.
    Loading {
        is_loading: bool,
        is_at_start: bool,
    },
}

/// A room whose messages are shown.
#[derive(Clone)]
pub struct OpenRoom {
    pub room: Room,
    pub timeline: Arc<Timeline>,
}

impl OpenRoom {
    pub async fn new(account: Account, id: OwnedRoomId) -> Result<Self> {
        let room = account.room(&id)?;
        let timeline = room
            .timeline_builder()
            .track_read_marker_and_receipts(TimelineReadReceiptTracking::MessageLikeEvents)
            .build()
            .await?;
        Ok(Self {
            room,
            timeline: Arc::new(timeline),
        })
    }

    /// Asks the server for everything that happens in this room, and only for the most important of
    /// what happens in others.
    pub async fn focus(self, account: Account) -> Result<()> {
        account
            .sync
            .room_list_service()
            .set_room_subscriptions(&[self.room.room_id()])
            .await;
        Ok(())
    }

    pub fn watch(&self) -> Feed<Vec<Change>> {
        let this = self.clone();
        Feed::new(|sender| async move {
            let members = this.timeline.clone();
            tokio::join!(
                this.watch_entries(sender.clone()),
                this.watch_typing(sender.clone()),
                this.watch_loading(sender),
                // Names and pictures arrive as soon as the server has sent them.
                async move { members.fetch_members().await },
            );
        })
    }

    async fn watch_entries(&self, sender: UnboundedSender<Vec<Change>>) {
        let (items, changes) = self.timeline.subscribe().await;
        pin_mut!(changes);
        let mut converter = Converter {
            open: self,
            people: HashMap::new(),
            asked: HashSet::new(),
        };
        let mut length = 0;
        let mut diffs = vec![VectorDiff::Reset { values: items }];
        loop {
            let mut result = Vec::with_capacity(diffs.len());
            for diff in diffs {
                let (range, items): (_, Vec<_>) = match diff {
                    VectorDiff::Append { values } => (length..length, values.into_iter().collect()),
                    VectorDiff::Clear => (0..length, vec![]),
                    VectorDiff::PushFront { value } => (0..0, vec![value]),
                    VectorDiff::PushBack { value } => (length..length, vec![value]),
                    VectorDiff::PopFront => (0..1, vec![]),
                    VectorDiff::PopBack => (length - 1..length, vec![]),
                    VectorDiff::Insert { index, value } => (index..index, vec![value]),
                    VectorDiff::Set { index, value } => (index..index + 1, vec![value]),
                    VectorDiff::Remove { index } => (index..index + 1, vec![]),
                    VectorDiff::Truncate { length: shorter } => (shorter..length, vec![]),
                    VectorDiff::Reset { values } => (0..length, values.into_iter().collect()),
                };
                length = length - range.len() + items.len();
                let mut entries = Vec::with_capacity(items.len());
                for item in items {
                    entries.push(Arc::new(converter.convert(&item).await));
                }
                result.push(Change::Entries(range, entries));
            }
            if sender.unbounded_send(result).is_err() {
                return;
            }
            match changes.next().await {
                Some(next) => diffs = next,
                None => return,
            }
        }
    }

    async fn watch_typing(&self, sender: UnboundedSender<Vec<Change>>) {
        let (_guard, mut typing) = self.room.subscribe_to_typing_notifications();
        while let Ok(ids) = typing.recv().await {
            let mut names = Vec::new();
            for id in ids {
                names.push(member_name(&self.room, &id).await);
            }
            _ = sender.unbounded_send(vec![Change::Typing(names)]);
        }
    }

    async fn watch_loading(&self, sender: UnboundedSender<Vec<Change>>) {
        let Some((mut status, changes)) = self.timeline.live_back_pagination_status().await else {
            return;
        };
        pin_mut!(changes);
        loop {
            let (is_loading, is_at_start) = match status {
                PaginationStatus::Paginating => (true, false),
                PaginationStatus::Idle { hit_timeline_start } => (false, hit_timeline_start),
            };
            _ = sender.unbounded_send(vec![Change::Loading {
                is_loading,
                is_at_start,
            }]);
            match changes.next().await {
                Some(next) => status = next,
                None => return,
            }
        }
    }
}

struct Converter<'a> {
    open: &'a OpenRoom,
    people: HashMap<OwnedUserId, Person>,
    /// The events whose quotes were asked for.
    asked: HashSet<OwnedEventId>,
}

impl Converter<'_> {
    async fn person(&mut self, id: &OwnedUserId) -> Person {
        if let Some(person) = self.people.get(id) {
            return person.clone();
        }
        match self.open.room.get_member_no_sync(id).await {
            Ok(Some(member)) => {
                let person = Person {
                    id: id.clone(),
                    name: member.name().to_owned(),
                    avatar: member.avatar_url().map(ToOwned::to_owned),
                };
                self.people.insert(id.clone(), person.clone());
                person
            }
            _ => Person {
                id: id.clone(),
                name: id.localpart().to_owned(),
                avatar: None,
            },
        }
    }

    async fn convert(&mut self, item: &TimelineItem) -> Entry {
        let kind = match item.kind() {
            TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(time)) => {
                EntryKind::Day(*time)
            }
            TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker) => EntryKind::NewMessages,
            TimelineItemKind::Virtual(VirtualTimelineItem::TimelineStart) => EntryKind::Start,
            TimelineItemKind::Event(event) => self.convert_event(event).await,
        };
        Entry {
            key: item.unique_id().0.clone(),
            kind,
        }
    }

    async fn convert_event(&mut self, event: &EventTimelineItem) -> EntryKind {
        let sender = match event.sender_profile() {
            TimelineDetails::Ready(profile) => Person {
                id: event.sender().to_owned(),
                name: profile
                    .display_name
                    .clone()
                    .unwrap_or_else(|| event.sender().localpart().to_owned()),
                avatar: profile.avatar_url.clone(),
            },
            _ => self.person(&event.sender().to_owned()).await,
        };
        let content = event.content();
        let Some(message) = content.as_msglike() else {
            return if is_worth_showing(content) {
                EntryKind::Event(describe(content, &sender.name).0)
            } else {
                EntryKind::Hidden
            };
        };

        let reply = message.in_reply_to.as_ref().map(|reply| {
            let content = match &reply.event {
                TimelineDetails::Ready(event) => {
                    let name = match &event.sender_profile {
                        TimelineDetails::Ready(profile) => profile.display_name.clone(),
                        _ => None,
                    }
                    .unwrap_or_else(|| event.sender.localpart().to_owned());
                    let text = describe(&event.content, &name).0;
                    Some((name, text))
                }
                TimelineDetails::Unavailable => {
                    if let Some(id) = event.event_id()
                        && self.asked.insert(id.to_owned())
                    {
                        let (timeline, id) = (self.open.timeline.clone(), id.to_owned());
                        tokio::spawn(async move { timeline.fetch_details_for_event(&id).await });
                    }
                    None
                }
                TimelineDetails::Pending => None,
                TimelineDetails::Error(_) => {
                    Some((String::new(), "This message can’t be shown".to_owned()))
                }
            };
            Quote {
                event_id: reply.event_id.clone(),
                content,
            }
        });

        let own_id = self.open.room.own_user_id().to_owned();
        let mut reactions = Vec::new();
        for (key, senders) in event.reactions().iter() {
            let mut names = Vec::new();
            for id in senders.keys() {
                names.push(if *id == own_id {
                    "You".to_owned()
                } else {
                    self.person(id).await.name
                });
            }
            reactions.push(Reaction {
                key: key.clone(),
                is_mine: senders.contains_key(&own_id),
                names,
            });
        }
        let mut readers = Vec::new();
        for id in event.read_receipts().keys() {
            if *id != own_id && id != event.sender() {
                readers.push(self.person(id).await);
            }
        }

        let body = match &message.kind {
            MsgLikeKind::Message(message) => {
                convert_message(message.msgtype(), event.contains_only_emojis())
            }
            MsgLikeKind::Sticker(sticker) => {
                let content = sticker.content();
                Body::Picture {
                    media: Media {
                        source: content.source.clone().into(),
                        name: content.body.clone(),
                        length: None,
                    },
                    size: pixels(content.info.width, content.info.height),
                    caption: None,
                }
            }
            MsgLikeKind::Redacted => Body::Deleted,
            MsgLikeKind::UnableToDecrypt(_) => Body::Locked,
            MsgLikeKind::Poll(poll) => {
                Body::Unsupported(poll.fallback_text().unwrap_or_else(|| "A poll".to_owned()))
            }
            MsgLikeKind::LiveLocation(_) => Body::Unsupported("A live location".to_owned()),
            MsgLikeKind::Other(_) => return EntryKind::Hidden,
        };
        EntryKind::Message(Box::new(Message {
            id: event.identifier(),
            event_id: event.event_id().map(ToOwned::to_owned),
            sender,
            is_own: event.is_own(),
            time: event.timestamp(),
            body,
            reply,
            reactions,
            delivery: match event.send_state() {
                Some(EventSendState::NotSentYet { .. }) => Delivery::Sending,
                Some(EventSendState::SendingFailed { .. }) => Delivery::Failed,
                Some(EventSendState::Sent { .. }) | None => Delivery::Sent,
            },
            is_edited: content
                .as_message()
                .is_some_and(|message| message.is_edited()),
            is_editable: event.is_editable(),
            can_be_replied_to: event.can_be_replied_to(),
            mentions_me: event.is_highlighted() && !event.is_own(),
            readers,
        }))
    }
}

fn pixels(width: Option<UInt>, height: Option<UInt>) -> Option<(u32, u32)> {
    let width = u32::try_from(u64::from(width?)).ok()?;
    let height = u32::try_from(u64::from(height?)).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

fn convert_message(message: &MessageType, is_jumbo: bool) -> Body {
    // Files with a caption have a type of their own for each kind, but the same fields.
    macro_rules! media {
        ($content:expr) => {{
            let content = $content;
            let media = Media {
                source: content.source.clone(),
                name: content.filename().to_owned(),
                length: content
                    .info
                    .as_ref()
                    .and_then(|info| info.size)
                    .map(u64::from),
            };
            let caption = content
                .caption()
                .map(|caption| Rich::new(caption, content.formatted_caption()));
            (media, caption)
        }};
    }
    match message {
        MessageType::Text(text) => Body::Text {
            plain: text.body.clone(),
            rich: Rich::new(&text.body, text.formatted.as_ref()),
            is_jumbo,
        },
        MessageType::Emote(emote) => Body::Emote(Rich::new(&emote.body, emote.formatted.as_ref())),
        MessageType::Notice(notice) => {
            Body::Notice(Rich::new(&notice.body, notice.formatted.as_ref()))
        }
        MessageType::ServerNotice(notice) => Body::Notice(Rich::from_plain(&notice.body)),
        MessageType::Image(content) => {
            let (media, caption) = media!(content);
            Body::Picture {
                media,
                size: content
                    .info
                    .as_ref()
                    .and_then(|info| pixels(info.width, info.height)),
                caption,
            }
        }
        MessageType::Video(content) => {
            let (media, caption) = media!(content);
            Body::File {
                media,
                kind: FileKind::Video,
                caption,
            }
        }
        MessageType::Audio(content) => {
            let (media, caption) = media!(content);
            Body::File {
                media,
                kind: FileKind::Audio,
                caption,
            }
        }
        MessageType::File(content) => {
            let (media, caption) = media!(content);
            Body::File {
                media,
                kind: FileKind::Document,
                caption,
            }
        }
        MessageType::Location(location) => Body::Unsupported(format!("📍 {}", location.body)),
        MessageType::VerificationRequest(_) => {
            Body::Unsupported("Asked to verify each other".to_owned())
        }
        other => Body::Unsupported(other.body().to_owned()),
    }
}

fn is_worth_showing(content: &TimelineItemContent) -> bool {
    match content {
        TimelineItemContent::MembershipChange(change) => !matches!(
            change.change(),
            None | Some(MembershipChange::None | MembershipChange::Error)
        ),
        TimelineItemContent::ProfileChange(change) => change.displayname_change().is_some(),
        TimelineItemContent::OtherState(state) => matches!(
            state.content(),
            AnyOtherStateEventContentChange::RoomName(_)
                | AnyOtherStateEventContentChange::RoomTopic(_)
                | AnyOtherStateEventContentChange::RoomAvatar(_)
                | AnyOtherStateEventContentChange::RoomEncryption(_)
                | AnyOtherStateEventContentChange::RoomCreate(_)
                | AnyOtherStateEventContentChange::RoomTombstone(_)
        ),
        TimelineItemContent::CallInvite | TimelineItemContent::RtcNotification { .. } => true,
        _ => false,
    }
}

/// Describes a message or an event in a line, and says whether that includes the name of `sender`.
pub fn describe(content: &TimelineItemContent, sender: &str) -> (String, bool) {
    let message = match content {
        TimelineItemContent::MsgLike(message) => message,
        TimelineItemContent::MembershipChange(change) => {
            let name = change
                .display_name()
                .unwrap_or_else(|| change.user_id().localpart().to_owned());
            let text = match change.change() {
                Some(MembershipChange::Joined | MembershipChange::InvitationAccepted) => {
                    format!("{name} joined")
                }
                Some(MembershipChange::Left) => format!("{name} left"),
                Some(MembershipChange::Invited) => format!("{sender} invited {name}"),
                Some(MembershipChange::Kicked) => format!("{sender} removed {name}"),
                Some(MembershipChange::Banned | MembershipChange::KickedAndBanned) => {
                    format!("{sender} banned {name}")
                }
                Some(MembershipChange::Unbanned) => format!("{sender} unbanned {name}"),
                Some(MembershipChange::InvitationRejected) => {
                    format!("{name} declined the invitation")
                }
                Some(MembershipChange::InvitationRevoked) => {
                    format!("{sender} withdrew the invitation for {name}")
                }
                Some(MembershipChange::Knocked) => format!("{name} asked to join"),
                Some(MembershipChange::KnockAccepted) => format!("{sender} let {name} in"),
                _ => format!("{name}’s membership changed"),
            };
            return (text, true);
        }
        TimelineItemContent::ProfileChange(change) => {
            let text = match change.displayname_change() {
                Some(names) => match (&names.old, &names.new) {
                    (Some(old), Some(new)) => format!("{old} is now called {new}"),
                    (None, Some(new)) => format!("{} is now called {new}", change.user_id()),
                    (_, None) => format!("{sender} removed their name"),
                },
                None => format!("{sender} changed their picture"),
            };
            return (text, true);
        }
        TimelineItemContent::OtherState(state) => {
            let text = match state.content() {
                AnyOtherStateEventContentChange::RoomName(change) => match change {
                    StateEventContentChange::Original { content, .. }
                        if !content.name.is_empty() =>
                    {
                        format!("{sender} named the room “{}”", content.name)
                    }
                    _ => format!("{sender} removed the room’s name"),
                },
                AnyOtherStateEventContentChange::RoomTopic(_) => {
                    format!("{sender} changed the topic")
                }
                AnyOtherStateEventContentChange::RoomAvatar(_) => {
                    format!("{sender} changed the room’s picture")
                }
                AnyOtherStateEventContentChange::RoomEncryption(_) => {
                    "Messages are end-to-end encrypted".to_owned()
                }
                AnyOtherStateEventContentChange::RoomCreate(_) => {
                    format!("{sender} created the room")
                }
                AnyOtherStateEventContentChange::RoomTombstone(_) => {
                    "This room was replaced by a new one".to_owned()
                }
                _ => format!("{sender} changed the room’s settings"),
            };
            return (text, true);
        }
        TimelineItemContent::CallInvite | TimelineItemContent::RtcNotification { .. } => {
            return (format!("{sender} started a call"), true);
        }
        TimelineItemContent::FailedToParseMessageLike { .. }
        | TimelineItemContent::FailedToParseState { .. } => {
            return ("A message that can’t be shown".to_owned(), false);
        }
    };
    let text = match &message.kind {
        MsgLikeKind::Message(message) => {
            let named = |icon: &str, caption: Option<&str>, name: &str| {
                format!("{icon} {}", caption.unwrap_or(name))
            };
            match message.msgtype() {
                MessageType::Emote(emote) => return (format!("{sender} {}", emote.body), true),
                MessageType::Image(image) => named("📷", image.caption(), "Photo"),
                MessageType::Video(video) => named("🎬", video.caption(), "Video"),
                MessageType::Audio(audio) => named("🎵", audio.caption(), audio.filename()),
                MessageType::File(file) => named("📎", file.caption(), file.filename()),
                MessageType::Location(_) => "📍 Location".to_owned(),
                MessageType::VerificationRequest(_) => "Asked to verify each other".to_owned(),
                other => other
                    .body()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            }
        }
        MsgLikeKind::Sticker(sticker) => sticker.content().body.clone(),
        MsgLikeKind::Poll(poll) => {
            format!("📊 {}", poll.fallback_text().unwrap_or("Poll".to_owned()))
        }
        MsgLikeKind::Redacted => "Message deleted".to_owned(),
        MsgLikeKind::UnableToDecrypt(_) => "🔒 Waiting for the key to this message".to_owned(),
        MsgLikeKind::Other(_) => "A message that can’t be shown".to_owned(),
        MsgLikeKind::LiveLocation(_) => "📍 Live location".to_owned(),
    };
    (text, false)
}
