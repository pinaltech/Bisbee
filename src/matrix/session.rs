//! Signing in and out, and staying signed in.

use anyhow::{Context as _, Result, anyhow, bail};
use futures_channel::oneshot;
use matrix_sdk::{
    Client,
    authentication::matrix::MatrixSession,
    encryption::{BackupDownloadStrategy, EncryptionSettings},
    ruma::{
        UserId,
        api::client::{
            account::register::v3::Request as RegisterRequest,
            session::get_login_types::v3::LoginType,
            uiaa::{AuthData, AuthType, Dummy, RegistrationToken},
        },
    },
};
use rand::distr::{Alphanumeric, SampleString as _};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DEVICE_NAME: &str = "Bisbee";

/// What it takes to continue a session after a restart.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    pub homeserver: String,
    /// The name of the folder with the message store.
    pub(super) store: String,
    pub(super) passphrase: String,
    pub session: MatrixSession,
}

/// Where Bisbee keeps its files. `BISBEE_DATA_DIR` overrides it, for a second profile.
pub fn data_directory() -> PathBuf {
    std::env::var_os("BISBEE_DATA_DIR").map_or_else(
        || {
            dirs::data_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("Bisbee")
        },
        PathBuf::from,
    )
}

fn store_directory(name: &str) -> PathBuf {
    data_directory().join("stores").join(name)
}

/// What a server lets people sign in with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Server {
    pub takes_passwords: bool,
    /// Whether signing in is possible in a browser.
    pub has_sso: bool,
}

/// Looks for a Matrix server at an address like `matrix.org` or `http://localhost:8008`.
pub async fn discover(address: String) -> Result<Server> {
    let client = Client::builder()
        .server_name_or_homeserver_url(&address)
        .build()
        .await
        .map_err(|_| anyhow!("There is no Matrix server at “{address}”."))?;
    let mut server = Server::default();
    for flow in client.matrix_auth().get_login_types().await?.flows {
        match flow {
            LoginType::Password(_) => server.takes_passwords = true,
            LoginType::Sso(_) => server.has_sso = true,
            _ => {}
        }
    }
    Ok(server)
}

pub enum Credentials {
    Password {
        user: String,
        password: String,
    },
    NewAccount {
        user: String,
        password: String,
        /// Some servers only let people in who have been given one.
        token: String,
    },
    /// Sends the address to open in a browser.
    Browser(oneshot::Sender<String>),
}

/// The server and the username someone means, who may have typed `@name:server`.
pub fn split_user_id(server: &str, user: &str) -> (String, String) {
    match UserId::parse(user) {
        Ok(id) if server.trim().is_empty() || server == id.server_name() => {
            (id.server_name().to_string(), id.localpart().to_owned())
        }
        Ok(id) => (server.trim().to_owned(), id.localpart().to_owned()),
        Err(_) => (
            server.trim().to_owned(),
            user.trim().trim_start_matches('@').to_owned(),
        ),
    }
}

async fn build_client(address: &str, store: &Path, passphrase: &str) -> Result<Client> {
    std::fs::create_dir_all(store).context("Couldn’t create the folder for messages")?;
    Ok(Client::builder()
        .server_name_or_homeserver_url(address)
        .sqlite_store(store, Some(passphrase))
        .handle_refresh_tokens()
        .with_encryption_settings(EncryptionSettings {
            auto_enable_cross_signing: true,
            backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
            auto_enable_backups: true,
        })
        .build()
        .await?)
}

pub async fn sign_in(address: String, credentials: Credentials) -> Result<(Client, Saved)> {
    let random = |length| Alphanumeric.sample_string(&mut rand::rng(), length);
    let (name, passphrase) = (random(16), random(40));
    let store = store_directory(&name);
    let client = match build_client(&address, &store, &passphrase).await {
        Ok(client) => client,
        Err(error) => {
            _ = std::fs::remove_dir_all(&store);
            tracing::warn!("no client for {address}: {error:#}");
            bail!("There is no Matrix server at “{address}”.");
        }
    };
    if let Err(error) = authenticate(&client, credentials).await {
        drop(client);
        _ = std::fs::remove_dir_all(&store);
        return Err(error);
    }
    let session = client
        .matrix_auth()
        .session()
        .context("The server didn’t start a session")?;
    let saved = Saved {
        homeserver: client.homeserver().to_string(),
        store: name,
        passphrase,
        session,
    };
    Ok((client, saved))
}

async fn authenticate(client: &Client, credentials: Credentials) -> Result<()> {
    let auth = client.matrix_auth();
    match credentials {
        Credentials::Password { user, password } => {
            auth.login_username(&user, &password)
                .initial_device_display_name(DEVICE_NAME)
                .request_refresh_token()
                .send()
                .await
                .map_err(|error| {
                    use matrix_sdk::ruma::api::error::ErrorKind;
                    match error.client_api_error_kind() {
                        Some(ErrorKind::Forbidden) => {
                            anyhow!("The username or password is wrong.")
                        }
                        _ => error.into(),
                    }
                })?;
        }
        Credentials::NewAccount {
            user,
            password,
            token,
        } => register(client, user, password, token).await?,
        Credentials::Browser(sender) => {
            auth.login_sso(|address| async move {
                _ = sender.send(address);
                Ok(())
            })
            .initial_device_display_name(DEVICE_NAME)
            .request_refresh_token()
            .send()
            .await?;
        }
    }
    Ok(())
}

async fn register(client: &Client, user: String, password: String, token: String) -> Result<()> {
    let request = |auth| {
        let mut request = RegisterRequest::new();
        request.username = Some(user.clone());
        request.password = Some(password.clone());
        request.initial_device_display_name = Some(DEVICE_NAME.to_owned());
        request.refresh_token = true;
        request.auth = auth;
        request
    };
    let auth = client.matrix_auth();
    // The first answer says what the server wants to see, a step at a time.
    let mut answer = auth.register(request(None)).await;
    for _ in 0..4 {
        let error = match answer {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let Some(info) = error.as_uiaa_response() else {
            return Err(error.into());
        };
        if let Some(problem) = &info.auth_error {
            bail!("{}", problem.message);
        }
        let can_do = |step: &AuthType| {
            matches!(step, AuthType::Dummy)
                || (matches!(step, AuthType::RegistrationToken) && !token.is_empty())
        };
        let next = info
            .flows
            .iter()
            .filter(|flow| flow.stages.iter().all(can_do))
            .find_map(|flow| {
                flow.stages
                    .iter()
                    .find(|step| !info.completed.contains(step))
            });
        let session = info.session.clone();
        let step = match next {
            Some(AuthType::Dummy) => {
                let mut dummy = Dummy::new();
                dummy.session = session;
                AuthData::Dummy(dummy)
            }
            Some(AuthType::RegistrationToken) => {
                let mut data = RegistrationToken::new(token.clone());
                data.session = session;
                AuthData::RegistrationToken(data)
            }
            _ if info
                .flows
                .iter()
                .any(|flow| flow.stages.contains(&AuthType::RegistrationToken)) =>
            {
                bail!("This server needs a registration token.")
            }
            _ => bail!("This server only creates accounts on its website."),
        };
        answer = auth.register(request(Some(step))).await;
    }
    bail!("The server keeps asking for more steps.")
}

/// Continues a session.
pub async fn restore(saved: &Saved) -> Result<Client> {
    let client = Client::builder()
        .homeserver_url(&saved.homeserver)
        .sqlite_store(store_directory(&saved.store), Some(&saved.passphrase))
        .handle_refresh_tokens()
        .with_encryption_settings(EncryptionSettings {
            auto_enable_cross_signing: true,
            backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
            auto_enable_backups: true,
        })
        .build()
        .await?;
    client.restore_session(saved.session.clone()).await?;
    Ok(client)
}

/// Deletes the messages kept on this computer.
pub fn forget(saved: &Saved) {
    if let Err(error) = std::fs::remove_dir_all(store_directory(&saved.store)) {
        tracing::warn!("couldn't delete the store: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_full_user_ids() {
        let split = |server, user| split_user_id(server, user);
        assert_eq!(
            split("", "@ada:example.org"),
            ("example.org".into(), "ada".into())
        );
        assert_eq!(
            split("http://localhost:8008", "@ada:localhost"),
            ("http://localhost:8008".into(), "ada".into())
        );
        assert_eq!(
            split(" matrix.org ", "ada "),
            ("matrix.org".into(), "ada".into())
        );
    }
}
