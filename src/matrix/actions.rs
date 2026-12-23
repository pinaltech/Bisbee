//! What can be done with messages and rooms.

use super::{account::Account, timeline::OpenRoom};
use anyhow::{Context as _, Result, bail};
use matrix_sdk::{
    Room, RoomMemberships,
    attachment::{AttachmentInfo, BaseFileInfo, BaseImageInfo},
    media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings},
    notification_settings::RoomNotificationMode,
    room::{RoomMemberRole, edit::EditedContent},
    ruma::{
        OwnedEventId, OwnedMxcUri, OwnedRoomId, OwnedUserId, UInt, UserId,
        api::client::receipt::create_receipt::v3::ReceiptType,
        events::{
            Mentions,
            room::{
                MediaSource,
                message::{
                    FormattedBody, RoomMessageEventContentWithoutRelation, TextMessageEventContent,
                },
            },
        },
    },
};
use matrix_sdk_ui::timeline::{
    AttachmentConfig, AttachmentSource, SendTarget, TimelineEventItemId,
};
use std::{collections::HashSet, path::PathBuf};

/// Something typed, ready to be sent.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub text: String,
    /// The people whose names follow an `@` in the text.
    pub mentions: Vec<(String, OwnedUserId)>,
}

impl Draft {
    fn content(&self) -> RoomMessageEventContentWithoutRelation {
        let (text, is_emote) = match self.text.strip_prefix("/me ") {
            Some(text) => (text, true),
            None => (self.text.as_str(), false),
        };
        let mut linked = text.to_owned();
        let mut mentions = Mentions::new();
        for (name, id) in &self.mentions {
            let name = format!("@{name}");
            if linked.contains(&name) {
                linked = linked.replace(&name, &format!("[{name}](https://matrix.to/#/{id})"));
                mentions.user_ids.insert(id.clone());
            }
        }
        let html = FormattedBody::markdown(&linked).map(|formatted| formatted.body);
        let content = match (html, is_emote) {
            (Some(html), false) => RoomMessageEventContentWithoutRelation::text_html(text, html),
            (None, false) => RoomMessageEventContentWithoutRelation::text_plain(text),
            (Some(html), true) => RoomMessageEventContentWithoutRelation::emote_html(text, html),
            (None, true) => RoomMessageEventContentWithoutRelation::emote_plain(text),
        };
        content.add_mentions(mentions)
    }
}

/// A file on its way into a room.
#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    File(PathBuf),
    /// Something from the clipboard.
    Data {
        name: String,
        bytes: Vec<u8>,
    },
}

impl Attachment {
    pub fn name(&self) -> String {
        match self {
            Self::File(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Self::Data { name, .. } => name.clone(),
        }
    }

    pub fn is_picture(&self) -> bool {
        mime_guess::from_path(self.name())
            .first_or_octet_stream()
            .type_()
            == mime::IMAGE
    }
}

impl OpenRoom {
    pub async fn send(self, draft: Draft, reply_to: Option<OwnedEventId>) -> Result<()> {
        let content = draft.content();
        match reply_to {
            Some(event) => self.timeline.send_reply(content, event).await?,
            None => {
                self.timeline
                    .send(content.with_relation(None).into())
                    .await?
            }
        };
        Ok(())
    }

    pub async fn edit(self, id: TimelineEventItemId, draft: Draft) -> Result<()> {
        let content = EditedContent::RoomMessage(draft.content());
        Ok(self.timeline.edit(&id, content).await?)
    }

    pub async fn attach(
        self,
        attachment: Attachment,
        caption: Option<String>,
        reply_to: Option<OwnedEventId>,
    ) -> Result<()> {
        let name = attachment.name();
        let mime = mime_guess::from_path(&name).first_or_octet_stream();
        let is_picture = attachment.is_picture();
        let bytes = match attachment {
            Attachment::File(path) => tokio::fs::read(&path)
                .await
                .with_context(|| format!("Couldn’t read “{name}”"))?,
            Attachment::Data { bytes, .. } => bytes,
        };
        if let Ok(limit) = self.room.client().load_or_fetch_max_upload_size().await
            && bytes.len() as u64 > u64::from(limit)
        {
            let limit = u64::from(limit) / 1_000_000;
            bail!("“{name}” is too large. This server takes files of up to {limit} MB.");
        }
        let size = UInt::new(bytes.len() as u64);
        let info = if is_picture {
            let pixels = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .ok()
                .and_then(|reader| reader.into_dimensions().ok());
            AttachmentInfo::Image(BaseImageInfo {
                width: pixels.map(|(width, _)| width.into()),
                height: pixels.map(|(_, height)| height.into()),
                size,
                ..Default::default()
            })
        } else {
            AttachmentInfo::File(BaseFileInfo { size })
        };
        let config = AttachmentConfig {
            info: Some(info),
            caption: caption.map(TextMessageEventContent::markdown),
            in_reply_to: reply_to,
            ..Default::default()
        };
        let source = AttachmentSource::Data {
            bytes,
            filename: name,
        };
        self.timeline
            .send_attachment(source, mime, config)
            .use_send_queue()
            .await?;
        Ok(())
    }

    pub async fn react(self, id: TimelineEventItemId, key: String) -> Result<()> {
        self.timeline.toggle_reaction(&id, &key).await?;
        Ok(())
    }

    pub async fn delete(self, id: TimelineEventItemId) -> Result<()> {
        Ok(self.timeline.redact(&id, None).await?)
    }

    pub async fn retry(self, id: TimelineEventItemId) -> Result<()> {
        self.room.send_queue().set_enabled(true);
        self.timeline.retry_send(&id, SendTarget::Event).await?;
        Ok(())
    }

    /// Loads older messages, and says whether these were the last.
    pub async fn load_older(self) -> Result<bool> {
        Ok(self.timeline.paginate_backwards(40).await?)
    }

    /// Tells the server, and also the others unless it `is_private`, that all messages were read.
    pub async fn mark_as_read(self, is_private: bool) -> Result<()> {
        let kind = if is_private {
            ReceiptType::ReadPrivate
        } else {
            ReceiptType::Read
        };
        self.timeline.mark_as_read(kind).await?;
        if self.room.is_marked_unread() {
            self.room.set_unread_flag(false).await?;
        }
        Ok(())
    }

    /// Moves the line above new messages below the ones that are there.
    pub async fn finish_reading(self) -> Result<()> {
        self.timeline.mark_as_read(ReceiptType::FullyRead).await?;
        Ok(())
    }

    pub async fn set_typing(self, is_typing: bool) -> Result<()> {
        Ok(self.room.typing_notice(is_typing).await?)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: OwnedUserId,
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
    /// What stands behind the name, such as Admin.
    pub role: Option<&'static str>,
    pub is_invited: bool,
    /// Whether emojis have been compared with them.
    pub is_verified: bool,
}

/// What can be seen and changed about a room.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub members: Vec<Member>,
    pub address: Option<String>,
    pub can_invite: bool,
    pub can_remove: bool,
    pub can_rename: bool,
    /// Whether messages of others can be deleted.
    pub can_delete: bool,
}

pub async fn load_details(room: Room) -> Result<Details> {
    use matrix_sdk::ruma::events::{StateEventType, room::member::MembershipState};

    let mut members = room.members(RoomMemberships::ACTIVE).await?;
    members.sort_by_key(|member| {
        (
            *member.membership() == MembershipState::Invite,
            std::cmp::Reverse(member.normalized_power_level()),
            member.name().to_lowercase(),
        )
    });
    let me = members.iter().find(|member| member.is_account_user());
    let encryption = room.client().encryption();
    let mut verified = HashSet::new();
    for member in &members {
        if let Ok(Some(identity)) = encryption.get_user_identity(member.user_id()).await
            && identity.is_verified()
        {
            verified.insert(member.user_id());
        }
    }
    Ok(Details {
        address: room.canonical_alias().map(|alias| alias.to_string()),
        can_invite: me.is_some_and(|me| me.can_invite()),
        can_remove: me.is_some_and(|me| me.can_kick()),
        can_delete: me.is_some_and(|me| me.can_redact_other()),
        can_rename: me.is_some_and(|me| me.can_send_state(StateEventType::RoomName)),
        members: members
            .iter()
            .map(|member| Member {
                id: member.user_id().to_owned(),
                name: member.name().to_owned(),
                avatar: member.avatar_url().map(ToOwned::to_owned),
                role: match member.suggested_role_for_power_level() {
                    RoomMemberRole::Creator => Some("Owner"),
                    RoomMemberRole::Administrator => Some("Admin"),
                    RoomMemberRole::Moderator => Some("Moderator"),
                    RoomMemberRole::User => None,
                },
                is_invited: *member.membership() == MembershipState::Invite,
                is_verified: verified.contains(member.user_id()),
            })
            .collect(),
    })
}

impl Details {
    pub fn is_verified(&self, user: &UserId) -> bool {
        self.members
            .iter()
            .any(|member| member.id == *user && member.is_verified)
    }
}

impl Account {
    pub async fn accept(self, id: OwnedRoomId) -> Result<()> {
        let room = self.room(&id)?;
        // Conversations between two stay that way after joining.
        let is_direct = room.is_direct().await.unwrap_or(false);
        room.join().await?;
        if is_direct {
            room.set_is_direct(true).await?;
        }
        self.stale.notify_one();
        Ok(())
    }

    /// Leaves a room, or declines an invitation.
    pub async fn leave(self, id: OwnedRoomId) -> Result<()> {
        Ok(self.room(&id)?.leave().await?)
    }

    pub async fn set_favorite(self, id: OwnedRoomId, is_favorite: bool) -> Result<()> {
        self.room(&id)?.set_is_favourite(is_favorite, None).await?;
        self.stale.notify_one();
        Ok(())
    }

    pub async fn set_muted(self, id: OwnedRoomId, is_muted: bool) -> Result<()> {
        let settings = self.client.notification_settings().await;
        let room = self.room(&id)?;
        if is_muted {
            settings
                .set_room_notification_mode(&id, RoomNotificationMode::Mute)
                .await?;
            room.update_cached_user_defined_notification_mode(RoomNotificationMode::Mute);
        } else {
            settings.delete_user_defined_room_rules(&id).await?;
            room.clear_user_defined_notification_mode();
        }
        self.stale.notify_one();
        Ok(())
    }

    pub async fn rename(self, id: OwnedRoomId, name: String) -> Result<()> {
        self.room(&id)?.set_name(name).await?;
        Ok(())
    }

    pub async fn set_topic(self, id: OwnedRoomId, topic: String) -> Result<()> {
        self.room(&id)?.set_room_topic(&topic).await?;
        Ok(())
    }

    pub async fn invite(self, id: OwnedRoomId, user: OwnedUserId) -> Result<()> {
        Ok(self.room(&id)?.invite_user_by_id(&user).await?)
    }

    pub async fn remove(self, id: OwnedRoomId, user: OwnedUserId) -> Result<()> {
        Ok(self.room(&id)?.kick_user(&user, None).await?)
    }

    /// Fetches a file, or a smaller version of a picture that is at least this many pixels wide.
    pub async fn fetch(self, source: MediaSource, thumbnail: Option<u32>) -> Result<Vec<u8>> {
        let format = match (thumbnail, &source) {
            // The server can't make thumbnails of what it can't read.
            (Some(side), MediaSource::Plain(_)) => {
                MediaFormat::Thumbnail(MediaThumbnailSettings::new(side.into(), side.into()))
            }
            _ => MediaFormat::File,
        };
        let request = MediaRequestParameters { source, format };
        Ok(self
            .client
            .media()
            .get_media_content(&request, true)
            .await?)
    }
}

/// Writes a file into the Downloads folder, under a name that isn't taken.
pub async fn save_download(name: String, bytes: Vec<u8>) -> Result<PathBuf> {
    let folder = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .context("There is no Downloads folder")?;
    tokio::fs::create_dir_all(&folder).await?;
    // The name comes from someone else, and must not lead out of the folder.
    let name = name.replace(['/', '\\', '\0'], "_");
    let name = match name.trim_start_matches('.') {
        "" => "File",
        name => name,
    };
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    for number in 1..1000 {
        let path = folder.join(if number == 1 {
            name.to_owned()
        } else {
            format!("{stem} {number}{extension}")
        });
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await;
        match file {
            Ok(_) => {
                tokio::fs::write(&path, bytes).await?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    bail!("There are too many files called “{name}”")
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::events::room::message::MessageType;

    #[test]
    fn drafts_link_mentions() {
        let draft = Draft {
            text: "hi @Ada, **look**".into(),
            mentions: vec![("Ada".into(), "@ada:example.org".try_into().unwrap())],
        };
        let content = draft.content();
        let MessageType::Text(text) = &content.msgtype else {
            panic!("it should be text")
        };
        assert_eq!(text.body, "hi @Ada, **look**");
        let html = &text.formatted.as_ref().unwrap().body;
        assert!(
            html.contains("https://matrix.to/#/@ada:example.org"),
            "{html}"
        );
        assert!(html.contains("<strong>look</strong>"), "{html}");
        assert_eq!(content.mentions.unwrap().user_ids.len(), 1);
    }

    #[test]
    fn plain_drafts_stay_plain() {
        let draft = Draft {
            text: "just words".into(),
            ..Default::default()
        };
        let MessageType::Text(text) = draft.content().msgtype else {
            panic!("it should be text")
        };
        assert!(text.formatted.is_none());
    }
}
