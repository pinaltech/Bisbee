//! Everything that talks to a Matrix server.
//!
//! The Matrix SDK needs Tokio, and GPUI has an executor of its own. What is here runs on Tokio, and
//! hands its results to the views as futures and [`Feed`]s that any executor can wait for.

pub mod account;
pub mod actions;
pub mod directory;
pub mod profile;
pub mod rich;
pub mod session;
pub mod timeline;
pub mod verification;

use anyhow::Result;
use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::StreamExt as _;
use matrix_sdk::ruma::api::error::ErrorKind;
use std::sync::LazyLock;
use tokio::{runtime::Runtime, task::JoinHandle};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .thread_name("matrix")
        .enable_all()
        .build()
        .expect("threads should be available")
});

/// Runs `work` on Tokio. It goes on even if the returned future is dropped.
pub fn run<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> impl Future<Output = Result<T>> + Send + 'static {
    let work = RUNTIME.spawn(work);
    async move { work.await? }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A stream of news from Tokio. What sends them stops when this is dropped.
pub struct Feed<T> {
    receiver: UnboundedReceiver<T>,
    _work: AbortOnDrop,
}

impl<T: Send + 'static> Feed<T> {
    fn new<F: Future<Output = ()> + Send + 'static>(
        work: impl FnOnce(UnboundedSender<T>) -> F,
    ) -> Self {
        let (sender, receiver) = unbounded();
        Self {
            receiver,
            _work: AbortOnDrop(RUNTIME.spawn(work(sender))),
        }
    }

    pub async fn next(&mut self) -> Option<T> {
        self.receiver.next().await
    }
}

/// Says what went wrong in words for the person using the app.
pub fn explain(error: &anyhow::Error) -> String {
    let kind = error
        .downcast_ref::<matrix_sdk::Error>()
        .and_then(|error| error.client_api_error_kind())
        .or_else(|| {
            error
                .downcast_ref::<matrix_sdk::HttpError>()
                .and_then(|error| error.client_api_error_kind())
        });
    match kind {
        Some(ErrorKind::LimitExceeded { .. }) => {
            return "The server is busy. Try again in a moment.".into();
        }
        Some(ErrorKind::UserInUse) => return "That username is already taken.".into(),
        Some(ErrorKind::InvalidUsername) => {
            return "Usernames can only have lowercase letters, digits and ._=-/".into();
        }
        Some(ErrorKind::WeakPassword) => return "Choose a longer password.".into(),
        Some(ErrorKind::UserDeactivated) => return "This account was deactivated.".into(),
        Some(ErrorKind::NotFound) => return "The server couldn’t find that.".into(),
        _ => {}
    }
    let text = format!("{error:#}");
    if text.contains("error sending request") || text.contains("dns error") {
        return "Can’t reach the server. Check your connection.".into();
    }
    text
}
