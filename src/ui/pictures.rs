//! Pictures from the server, and what is shown until they arrive.

use super::theme;
use crate::matrix::{self, account::Account};
use havasu_ui::{gpui::*, prelude::*};
use matrix_sdk::ruma::{OwnedMxcUri, events::room::MediaSource};
use std::{collections::HashMap, sync::Arc};

/// Pictures that are kept in memory.
const LIMIT: usize = 400;

enum Picture {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

#[derive(Default)]
struct Pictures {
    account: Option<Account>,
    known: HashMap<(OwnedMxcUri, Option<u32>), Picture>,
}

impl Global for Pictures {}

/// Sets whose pictures these are, and forgets those of anyone else.
pub fn set_account(account: Option<Account>, cx: &mut App) {
    cx.set_global(Pictures {
        account,
        known: HashMap::new(),
    });
}

fn decode(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = image::guess_format(&bytes).ok()?;
    let format = ImageFormat::from_mime_type(format.to_mime_type())?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// A picture, or nothing until it has arrived. With `side`, it may be a smaller version of about
/// that many pixels.
pub fn picture(source: &MediaSource, side: Option<u32>, cx: &mut App) -> Option<Arc<Image>> {
    let uri = match source {
        MediaSource::Plain(uri) => uri.clone(),
        MediaSource::Encrypted(file) => file.url.clone(),
    };
    let key = (uri, side);
    let pictures = cx.default_global::<Pictures>();
    match pictures.known.get(&key) {
        Some(Picture::Ready(image)) => return Some(image.clone()),
        Some(_) => return None,
        None => {}
    }
    let account = pictures.account.clone()?;
    if pictures.known.len() >= LIMIT {
        pictures
            .known
            .retain(|_, picture| matches!(picture, Picture::Loading));
    }
    pictures.known.insert(key.clone(), Picture::Loading);
    let user = account.user_id.clone();
    let fetching = matrix::run(account.fetch(source.clone(), side));
    cx.spawn(async move |cx| {
        let picture = match fetching.await {
            Ok(bytes) => decode(bytes).map_or(Picture::Failed, Picture::Ready),
            Err(error) => {
                tracing::warn!("couldn't load a picture: {error:#}");
                Picture::Failed
            }
        };
        cx.update(|cx| {
            let pictures = cx.default_global::<Pictures>();
            // Someone else may have signed in since.
            if pictures
                .account
                .as_ref()
                .is_some_and(|account| account.user_id == user)
            {
                pictures.known.insert(key, picture);
                cx.refresh_windows();
            }
        });
    })
    .detach();
    None
}

/// Whether loading a picture was given up.
pub fn has_failed(source: &MediaSource, side: Option<u32>, cx: &App) -> bool {
    let uri = match source {
        MediaSource::Plain(uri) => uri.clone(),
        MediaSource::Encrypted(file) => file.url.clone(),
    };
    cx.try_global::<Pictures>()
        .and_then(|pictures| pictures.known.get(&(uri, side)))
        .is_some_and(|picture| matches!(picture, Picture::Failed))
}

fn initials(name: &str) -> String {
    let mut words = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|character| character.is_alphanumeric()));
    let first = words.next();
    let last = words.next_back();
    first
        .into_iter()
        .chain(last)
        .flat_map(char::to_uppercase)
        .collect()
}

/// The round picture of a person or a room, or its initials.
pub fn avatar(
    id: &str,
    name: &str,
    uri: Option<&OwnedMxcUri>,
    size: f32,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let image = uri.and_then(|uri| picture(&MediaSource::Plain(uri.clone()), Some(96), cx));
    let (light, deep) = theme::identity_colors(id);
    div()
        .relative()
        .flex()
        .flex_none()
        .size(px(size))
        .items_center()
        .justify_center()
        .rounded_full()
        .overflow_hidden()
        .map(|circle| match image {
            Some(image) => circle.child(
                img(image)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            ),
            None => circle
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(light, 0.),
                    linear_color_stop(deep, 1.),
                ))
                .text_color(rgb(0xffffff))
                .text_size(px(size * 0.4))
                .line_height(px(size * 0.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials(name)),
        })
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn makes_initials() {
        assert_eq!(initials("ada lovelace"), "AL");
        assert_eq!(initials("Ada King Lovelace"), "AL");
        assert_eq!(initials("#design"), "D");
        assert_eq!(initials("🌊"), "");
    }
}
