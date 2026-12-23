//! Finding people and rooms, and starting conversations.

use super::account::Account;
use anyhow::{Result, anyhow};
use matrix_sdk::ruma::{
    OwnedMxcUri, OwnedRoomId, OwnedRoomOrAliasId, OwnedUserId, UserId,
    api::client::{
        directory::get_public_rooms_filtered::v3::Request as PublicRoomsRequest,
        room::{
            Visibility,
            create_room::v3::{Request as CreateRequest, RoomPreset},
        },
    },
    events::{InitialStateEvent, room::encryption::RoomEncryptionEventContent},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: OwnedUserId,
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PublicRoom {
    pub id: OwnedRoomId,
    pub address: Option<String>,
    pub name: String,
    pub topic: Option<String>,
    pub avatar: Option<OwnedMxcUri>,
    pub members: u64,
}

pub struct NewRoom {
    pub name: String,
    pub topic: String,
    pub is_public: bool,
    pub is_encrypted: bool,
    pub people: Vec<OwnedUserId>,
}

impl Account {
    pub async fn find_people(self, search: String) -> Result<Vec<Profile>> {
        let response = self.client.search_users(&search, 20).await?;
        let mut people: Vec<_> = response
            .results
            .into_iter()
            .map(|user| Profile {
                name: user
                    .display_name
                    .unwrap_or_else(|| user.user_id.localpart().to_owned()),
                id: user.user_id,
                avatar: user.avatar_url,
            })
            .filter(|profile| profile.id != self.user_id)
            .collect();
        // Not everyone is in the directory, but a full ID says enough.
        if let Ok(id) = UserId::parse(&search)
            && id != self.user_id
            && people.iter().all(|profile| profile.id != id)
            && let Ok(profile) = self.client.account().fetch_user_profile_of(&id).await
        {
            let field = |name: &str| {
                profile
                    .get(name)
                    .and_then(|value| value.as_str().map(ToOwned::to_owned))
            };
            let person = Profile {
                name: field("displayname").unwrap_or_else(|| id.localpart().to_owned()),
                avatar: field("avatar_url").map(Into::into),
                id,
            };
            people.insert(0, person);
        }
        Ok(people)
    }

    /// The conversation with someone, which is started if there is none.
    pub async fn talk_to(self, user: OwnedUserId) -> Result<OwnedRoomId> {
        let room = match self.client.get_dm_room(&user) {
            Some(room) => room,
            None => self.client.create_dm(&user).await?,
        };
        Ok(room.room_id().to_owned())
    }

    pub async fn create(self, new: NewRoom) -> Result<OwnedRoomId> {
        let mut request = CreateRequest::new();
        request.name = Some(new.name);
        request.topic = Some(new.topic).filter(|topic| !topic.is_empty());
        request.invite = new.people;
        (request.preset, request.visibility) = if new.is_public {
            (Some(RoomPreset::PublicChat), Visibility::Public)
        } else {
            (Some(RoomPreset::PrivateChat), Visibility::Private)
        };
        if new.is_encrypted {
            let content = RoomEncryptionEventContent::with_recommended_defaults();
            request
                .initial_state
                .push(InitialStateEvent::with_empty_state_key(content).to_raw_any());
        }
        let room = self.client.create_room(request).await?;
        Ok(room.room_id().to_owned())
    }

    pub async fn find_rooms(self, search: String) -> Result<Vec<PublicRoom>> {
        let mut request = PublicRoomsRequest::new();
        request.limit = Some(30_u32.into());
        request.filter.generic_search_term = Some(search).filter(|search| !search.is_empty());
        let response = self.client.public_rooms_filtered(request).await?;
        Ok(response
            .chunk
            .into_iter()
            .map(|room| {
                let address = room.canonical_alias.map(|alias| alias.to_string());
                PublicRoom {
                    name: room
                        .name
                        .or_else(|| address.clone())
                        .unwrap_or_else(|| room.room_id.to_string()),
                    id: room.room_id,
                    address,
                    topic: room.topic.filter(|topic| !topic.trim().is_empty()),
                    avatar: room.avatar_url,
                    members: room.num_joined_members.into(),
                }
            })
            .collect())
    }

    /// Joins a room by its address, like `#matrix:matrix.org`.
    pub async fn join(self, address: String) -> Result<OwnedRoomId> {
        let address = OwnedRoomOrAliasId::try_from(address.trim())
            .map_err(|_| anyhow!("Addresses look like #room:server.org"))?;
        let room = self.client.join_room_by_id_or_alias(&address, &[]).await?;
        Ok(room.room_id().to_owned())
    }
}
