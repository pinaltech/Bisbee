//! Our own account: how others see it, where it is signed in, and how its keys are kept.

use super::account::Account;
use anyhow::{Context as _, Result, bail};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedDeviceId, OwnedMxcUri};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnProfile {
    pub name: String,
    pub avatar: Option<OwnedMxcUri>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: OwnedDeviceId,
    pub name: String,
    pub last_seen: Option<MilliSecondsSinceUnixEpoch>,
    pub is_this: bool,
    pub is_verified: bool,
}

impl Account {
    pub async fn load_profile(self) -> Result<OwnProfile> {
        let account = self.client.account();
        Ok(OwnProfile {
            name: account
                .get_display_name()
                .await?
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| self.user_id.localpart().to_owned()),
            avatar: account.get_avatar_url().await?,
        })
    }

    pub async fn set_name(self, name: String) -> Result<()> {
        Ok(self.client.account().set_display_name(Some(&name)).await?)
    }

    pub async fn set_picture(self, path: PathBuf) -> Result<()> {
        let kind = mime_guess::from_path(&path).first_or_octet_stream();
        if kind.type_() != mime::IMAGE {
            bail!("Choose a picture, such as a PNG or a JPEG.");
        }
        let bytes = tokio::fs::read(&path)
            .await
            .context("Couldn’t read the picture")?;
        self.client.account().upload_avatar(&kind, bytes).await?;
        Ok(())
    }

    pub async fn load_devices(self) -> Result<Vec<Device>> {
        let known = self
            .client
            .encryption()
            .get_user_devices(&self.user_id)
            .await?;
        let mut devices: Vec<_> = self
            .client
            .devices()
            .await?
            .devices
            .into_iter()
            .map(|device| Device {
                is_this: self.client.device_id() == Some(&device.device_id),
                is_verified: known
                    .get(&device.device_id)
                    .is_some_and(|device| device.is_cross_signed_by_owner()),
                name: device
                    .display_name
                    .unwrap_or_else(|| device.device_id.to_string()),
                last_seen: device.last_seen_ts,
                id: device.device_id,
            })
            .collect();
        devices.sort_by_key(|device| (!device.is_this, std::cmp::Reverse(device.last_seen)));
        Ok(devices)
    }

    /// Keeps the keys of encrypted messages on the server, and returns what unlocks them.
    pub async fn enable_recovery(self) -> Result<String> {
        Ok(self.client.encryption().recovery().enable().await?)
    }

    /// Fetches the keys, and trusts this device from then on.
    pub async fn recover(self, key: String) -> Result<()> {
        self.client
            .encryption()
            .recovery()
            .recover(key.trim())
            .await
            .context("That recovery key doesn’t fit")?;
        Ok(())
    }
}
