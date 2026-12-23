//! What is remembered between launches.

use crate::matrix::session::{Saved, data_directory};
use anyhow::{Context as _, Result};
use havasu_ui::{Appearance, gpui::*, set_accent_color, set_appearance};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::theme;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// 0 follows the system, 1 is light, 2 is dark.
    pub appearance: usize,
    pub accent: usize,
    pub wallpaper: usize,
    pub notifies: bool,
    /// Whether others see when messages were read, and that one is typing.
    pub shares_typing: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: 0,
            accent: 0,
            wallpaper: 1,
            notifies: true,
            shares_typing: true,
        }
    }
}

impl Global for Preferences {}

impl Preferences {
    fn path() -> PathBuf {
        data_directory().join("preferences.json")
    }

    pub fn load(cx: &mut App) {
        let preferences: Self = std::fs::read(Self::path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        preferences.apply(cx);
    }

    pub fn of(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut preferences = Self::of(cx);
        change(&mut preferences);
        let result = serde_json::to_vec_pretty(&preferences)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_private(&Self::path(), &bytes));
        if let Err(error) = result {
            tracing::warn!("couldn't save the preferences: {error:#}");
        }
        preferences.apply(cx);
    }

    fn apply(self, cx: &mut App) {
        let appearance = match self.appearance {
            1 => Appearance::Light,
            2 => Appearance::Dark,
            _ => Appearance::System,
        };
        let (_, accent) = theme::ACCENTS[self.accent.min(theme::ACCENTS.len() - 1)];
        cx.set_global(self);
        set_appearance(cx, appearance);
        set_accent_color(cx, rgb(accent));
    }
}

/// Writes a file that only its owner can read.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;

    let folder = path.parent().context("The file is nowhere")?;
    std::fs::create_dir_all(folder)?;
    // A crash while writing must not leave half a file.
    let draft = path.with_extension("new");
    _ = std::fs::remove_file(&draft);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&draft)?.write_all(bytes)?;
    std::fs::rename(&draft, path)?;
    Ok(())
}

const KEYCHAIN_ADDRESS: &str = "bisbee://account";

fn session_path() -> PathBuf {
    data_directory().join("session.json")
}

/// A second profile must not take the session of the first from the keychain.
fn uses_keychain() -> bool {
    std::env::var_os("BISBEE_DATA_DIR").is_none()
}

/// Keeps the session in the system's keychain, or in a private file where there is none.
pub fn save_session(saved: &Saved, cx: &App) -> Task<()> {
    let bytes = match serde_json::to_vec(saved) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::error!("couldn't save the session: {error}");
            return Task::ready(());
        }
    };
    let writing = uses_keychain().then(|| {
        cx.write_credentials(
            KEYCHAIN_ADDRESS,
            saved.session.meta.user_id.as_str(),
            &bytes,
        )
    });
    cx.background_spawn(async move {
        if let Some(writing) = writing {
            match writing.await {
                Ok(()) => {
                    _ = std::fs::remove_file(session_path());
                    return;
                }
                Err(error) => tracing::info!("no keychain, using a file: {error:#}"),
            }
        }
        if let Err(error) = write_private(&session_path(), &bytes) {
            tracing::error!("couldn't save the session: {error:#}");
        }
    })
}

pub fn load_session(cx: &App) -> Task<Option<Saved>> {
    let file = std::fs::read(session_path()).ok();
    let reading =
        (file.is_none() && uses_keychain()).then(|| cx.read_credentials(KEYCHAIN_ADDRESS));
    cx.background_spawn(async move {
        let bytes = match (file, reading) {
            (Some(bytes), _) => bytes,
            (None, Some(reading)) => reading.await.ok()??.1,
            (None, None) => return None,
        };
        serde_json::from_slice(&bytes).ok()
    })
}

pub fn delete_session(cx: &App) {
    _ = std::fs::remove_file(session_path());
    if uses_keychain() {
        cx.delete_credentials(KEYCHAIN_ADDRESS).detach();
    }
}
