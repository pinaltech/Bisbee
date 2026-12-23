//! Making sure that nobody is listening in, by comparing emojis.

use super::{
    Feed,
    account::{Account, News},
};
use anyhow::{Context as _, Result};
use futures_channel::mpsc::UnboundedSender;
use futures_util::StreamExt as _;
use matrix_sdk::{
    Client, Room,
    encryption::verification::{
        SasState, SasVerification, Verification, VerificationRequest, VerificationRequestState,
    },
    ruma::{
        OwnedUserId,
        events::{
            key::verification::request::ToDeviceKeyVerificationRequestEvent,
            room::message::{MessageType, OriginalSyncRoomMessageEvent},
        },
    },
};
use std::time::Duration;

/// Tells about verifications that others start.
pub fn listen(client: &Client, sender: UnboundedSender<News>) {
    let to_device = sender.clone();
    client.add_event_handler(
        move |event: ToDeviceKeyVerificationRequestEvent, client: Client| {
            let sender = to_device.clone();
            async move {
                let request = client
                    .encryption()
                    .get_verification_request(&event.sender, event.content.transaction_id.as_str())
                    .await;
                if let Some(request) = request {
                    _ = sender.unbounded_send(News::Verification(request));
                }
            }
        },
    );
    client.add_event_handler(
        move |event: OriginalSyncRoomMessageEvent, _: Room, client: Client| {
            let sender = sender.clone();
            async move {
                if !matches!(event.content.msgtype, MessageType::VerificationRequest(_))
                    || Some(&*event.sender) == client.user_id()
                {
                    return;
                }
                let request = client
                    .encryption()
                    .get_verification_request(&event.sender, event.event_id.as_str())
                    .await;
                if let Some(request) = request
                    && !request.is_done()
                    && !request.is_cancelled()
                    && !is_over(&client, &event).await
                {
                    _ = sender.unbounded_send(News::Verification(request));
                }
            }
        },
    );
}

/// Whether nobody waits for an answer to this request any more, which happens when it is only
/// found now: requests are valid for ten minutes, and another device of ours may have been faster.
async fn is_over(client: &Client, event: &OriginalSyncRoomMessageEvent) -> bool {
    let age = event
        .origin_server_ts
        .to_system_time()
        .and_then(|time| time.elapsed().ok())
        .unwrap_or_default();
    let is_verified = client
        .encryption()
        .get_user_identity(&event.sender)
        .await
        .is_ok_and(|identity| identity.is_some_and(|identity| identity.is_verified()));
    age > Duration::from_secs(600) || (is_verified && age > Duration::from_secs(30))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The other side has to accept.
    Waiting,
    /// We have to accept.
    Asked,
    /// Both sides are getting ready.
    Preparing,
    /// Symbols and what they are called.
    Compare(Vec<(&'static str, &'static str)>),
    /// We said that they match, and the other side has yet to.
    Confirming,
    Done,
    Cancelled(String),
}

pub enum Progress {
    Step(Step),
    /// Lets the emojis be confirmed.
    Comparing(SasVerification),
}

impl Account {
    /// Asks our other devices, or someone else, to compare emojis.
    pub async fn verify(self, user: OwnedUserId) -> Result<VerificationRequest> {
        let encryption = self.client.encryption();
        let identity = match encryption.get_user_identity(&user).await? {
            Some(identity) => identity,
            None => encryption
                .request_user_identity(&user)
                .await?
                .context("They have to set up encryption first.")?,
        };
        Ok(identity.request_verification().await?)
    }
    pub fn watch_verification(self, request: VerificationRequest) -> Feed<Progress> {
        Feed::new(|sender| async move {
            let step = |step| _ = sender.unbounded_send(Progress::Step(step));
            let mut changes = request.changes();
            let mut state = request.state();
            let sas = loop {
                match state {
                    VerificationRequestState::Created { .. } => step(Step::Waiting),
                    VerificationRequestState::Requested { .. } => step(Step::Asked),
                    VerificationRequestState::Ready { .. } => {
                        step(Step::Preparing);
                        // If both start, the two attempts get in each other's way.
                        if request.we_started()
                            && let Err(error) = request.start_sas().await
                        {
                            step(Step::Cancelled(error.to_string()));
                            return;
                        }
                    }
                    VerificationRequestState::Transitioned {
                        verification: Verification::SasV1(sas),
                    } => break sas,
                    VerificationRequestState::Transitioned { .. } => {}
                    VerificationRequestState::Done => {
                        step(Step::Done);
                        return;
                    }
                    VerificationRequestState::Cancelled(info) => {
                        step(Step::Cancelled(info.reason().to_owned()));
                        return;
                    }
                }
                match changes.next().await {
                    Some(next) => state = next,
                    None => return,
                }
            };
            _ = sender.unbounded_send(Progress::Comparing(sas.clone()));
            let mut changes = sas.changes();
            let mut state = sas.state();
            loop {
                if matches!(
                    state,
                    SasState::Accepted { .. }
                        | SasState::KeysExchanged { .. }
                        | SasState::Done { .. }
                ) && sas.room_id().is_some()
                {
                    tokio::spawn(self.clone().send_answers());
                }
                match state {
                    SasState::Started { .. } if !sas.we_started() => {
                        if let Err(error) = sas.accept().await {
                            step(Step::Cancelled(error.to_string()));
                            return;
                        }
                    }
                    SasState::KeysExchanged {
                        emojis: Some(emojis),
                        ..
                    } => step(Step::Compare(
                        emojis
                            .emojis
                            .iter()
                            .map(|emoji| (emoji.symbol, emoji.description))
                            .collect(),
                    )),
                    SasState::Confirmed => step(Step::Confirming),
                    SasState::Done { .. } => {
                        step(Step::Done);
                        return;
                    }
                    SasState::Cancelled(info) => {
                        step(Step::Cancelled(info.reason().to_owned()));
                        return;
                    }
                    _ => {}
                }
                match changes.next().await {
                    Some(next) => state = next,
                    None => return,
                }
            }
        })
    }

    /// The SDK queues its part of a verification, and sends that when it next asks the server for
    /// encryption news. That can be half a minute away if the verification happens in a room, so
    /// this makes it ask now.
    async fn send_answers(self) {
        // The state changes shortly before the answer is queued.
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.sync.stop().await;
        self.sync.start().await;
    }
}
