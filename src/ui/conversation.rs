//! The messages of a room, and the field to write one.

use super::text_field::TextField;
use super::{
    emoji::{Chosen, EmojiPicker},
    pictures::avatar,
    settings_store::Preferences,
    theme::{self, MARGIN},
    widgets::{dots, icon_button, popover},
};
use crate::matrix::{
    self,
    account::{Account, RoomSummary},
    actions::{Attachment, Details, Draft, load_details, save_download},
    timeline::{Body, Change, Delivery, Entry, EntryKind, Media, Message, OpenRoom},
};
use anyhow::Result;
use havasu_ui::{Glass, Menu, WindowButtons, edit, gpui::*, prelude::*};
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedUserId};
use matrix_sdk_ui::timeline::TimelineEventItemId;
use std::{cell::Cell, collections::HashSet, ops::Range, rc::Rc, sync::Arc, time::Duration};

/// How many lines the field shows before it scrolls.
const MAX_LINES: usize = 9;
const COMPOSER: ControlSize = ControlSize::Large;
/// Messages that are loaded at first, if there are as many.
const ENOUGH: usize = 25;

pub enum ConversationEvent {
    /// Something went wrong.
    Problem(String),
    /// Something went well, and can be looked at in this folder.
    Saved(std::path::PathBuf),
    /// Shows a picture in full.
    View(Media),
    ToggleDetails,
}

impl EventEmitter<ConversationEvent> for Conversation {}

/// What the field is for.
enum Mode {
    New,
    Reply(Message),
    Edit(Message),
}

/// Who an emoji is for.
enum Recipient {
    Draft,
    Message(TimelineEventItemId),
}

struct Picking {
    recipient: Recipient,
    position: Point<Pixels>,
    picker: Entity<EmojiPicker>,
    _subscription: Subscription,
}

pub struct Conversation {
    account: Account,
    pub(super) summary: Arc<RoomSummary>,
    open: Option<OpenRoom>,
    pub(super) entries: Vec<Arc<Entry>>,
    pub details: Details,
    list: ListState,
    /// How much of the view is behind the panels at its left and right.
    pub(super) insets: (Pixels, Pixels),
    typing: Vec<String>,
    is_loading: bool,
    is_at_start: bool,
    has_entries: bool,
    problem: Option<String>,
    is_visible: bool,
    /// The last message that the server knows we have read.
    read: Option<OwnedEventId>,
    /// Messages that arrived while older ones were looked at.
    missed: usize,

    text: SharedString,
    /// Changes when the text is replaced, so that the field starts anew.
    generation: usize,
    mentions: Vec<(String, OwnedUserId)>,
    attachments: Vec<Attachment>,
    mode: Mode,
    pub(super) focus: FocusHandle,
    field_width: Rc<Cell<Pixels>>,
    composer_height: Rc<Cell<Pixels>>,
    suggestion: usize,
    /// The text for which suggestions were turned down.
    dismissed: Option<SharedString>,

    menu: Option<(Message, Point<Pixels>)>,
    picking: Option<Picking>,
    downloads: HashSet<String>,
    highlighted: Option<OwnedEventId>,
    _work: Option<Task<()>>,
    search: Option<Task<()>>,
    _activation: Subscription,
}

impl Conversation {
    pub fn new(
        account: Account,
        summary: Arc<RoomSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        list.set_scroll_handler(cx.listener(|_, event: &ListScrollEvent, window, cx| {
            let (start, is_at_end) = (event.visible_range.start, event.is_following_tail);
            // The list can't be asked anything until it is done with scrolling.
            cx.defer_in(window, move |this, window, cx| {
                if start < 8 {
                    this.load_older(cx);
                }
                if is_at_end {
                    this.missed = 0;
                }
                this.mark_as_read(window, cx);
                cx.notify();
            });
        }));
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.mark_as_read(window, cx);
        });
        let mut this = Self {
            account,
            summary,
            open: None,
            entries: Vec::new(),
            details: Details::default(),
            list,
            insets: Default::default(),
            typing: Vec::new(),
            is_loading: true,
            is_at_start: false,
            has_entries: false,
            problem: None,
            is_visible: true,
            read: None,
            missed: 0,
            text: SharedString::default(),
            generation: 0,
            mentions: Vec::new(),
            attachments: Vec::new(),
            mode: Mode::New,
            focus: cx.focus_handle(),
            field_width: Rc::new(Cell::new(px(400.))),
            composer_height: Rc::new(Cell::new(px(56.))),
            suggestion: 0,
            dismissed: None,
            menu: None,
            picking: None,
            downloads: HashSet::new(),
            highlighted: None,
            _work: None,
            search: None,
            _activation: activation,
        };
        this.start(window, cx);
        this
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opening = matrix::run(OpenRoom::new(self.account.clone(), self.summary.id.clone()));
        self.problem = None;
        self._work = Some(cx.spawn_in(window, async move |this, cx| {
            let open = match opening.await {
                Ok(open) => open,
                Err(error) => {
                    _ = this.update(cx, |this, cx| {
                        this.problem = Some(matrix::explain(&error));
                        cx.notify();
                    });
                    return;
                }
            };
            let mut feed = open.watch();
            let result = this.update_in(cx, |this, window, cx| {
                this.open = Some(open);
                this.set_visible(this.is_visible, window, cx);
                this.reload_details(cx);
            });
            if result.is_err() {
                return;
            }
            while let Some(changes) = feed.next().await {
                let result = this.update_in(cx, |this, window, cx| {
                    for change in changes {
                        this.apply(change, cx);
                    }
                    this.mark_as_read(window, cx);
                    cx.notify();
                });
                if result.is_err() {
                    return;
                }
            }
        }));
    }

    fn apply(&mut self, change: Change, cx: &mut Context<Self>) {
        match change {
            Change::Entries(range, entries) => {
                let count = entries.len();
                let is_at_end = range.end == self.entries.len();
                if is_at_end && self.has_entries && !self.list.is_following_tail() {
                    self.missed += entries
                        .iter()
                        .skip(range.len())
                        .filter(|entry| {
                            matches!(&entry.kind, EntryKind::Message(message) if !message.is_own)
                        })
                        .count();
                }
                self.has_entries = true;
                self.entries.splice(range.clone(), entries);
                self.list.splice(range.clone(), count);
                // The neighbors may have been the first or last of their person.
                let before = range.start.saturating_sub(1)..range.start;
                let end = range.start + count;
                let after = end..(end + 1).min(self.entries.len());
                for neighbor in [before, after] {
                    if !neighbor.is_empty() {
                        self.list.remeasure_items(neighbor);
                    }
                }
                let messages = self
                    .entries
                    .iter()
                    .filter(|entry| matches!(entry.kind, EntryKind::Message(_)))
                    .count();
                if messages < ENOUGH {
                    self.load_older(cx);
                }
            }
            Change::Typing(names) => self.typing = names,
            Change::Loading {
                is_loading,
                is_at_start,
            } => {
                self.is_loading = is_loading;
                self.is_at_start |= is_at_start;
            }
        }
    }

    pub fn set_summary(&mut self, summary: Arc<RoomSummary>, cx: &mut Context<Self>) {
        if self.summary != summary {
            if self.summary.members != summary.members {
                self.reload_details(cx);
            }
            self.summary = summary;
            cx.notify();
        }
    }

    /// Whether anything would be lost with this view.
    pub fn has_draft(&self) -> bool {
        !self.text.trim().is_empty() || !self.attachments.is_empty()
    }

    pub fn reload_details(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let loading = matrix::run(load_details(open.room.clone()));
        cx.spawn(async move |this, cx| match loading.await {
            Ok(details) => {
                _ = this.update(cx, |this, cx| {
                    this.details = details;
                    cx.notify();
                });
            }
            Err(error) => tracing::warn!("no members: {error:#}"),
        })
        .detach();
    }

    /// Tells whether this is the conversation that is shown.
    pub fn set_visible(&mut self, is_visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        let was_visible = std::mem::replace(&mut self.is_visible, is_visible);
        let Some(open) = self.open.clone() else {
            return;
        };
        if is_visible {
            self.perform(open.focus(self.account.clone()), cx);
            self.mark_as_read(window, cx);
        } else if was_visible {
            self.menu = None;
            self.picking = None;
            if self.read.is_some() {
                self.perform(open.clone().finish_reading(), cx);
            }
            if !self.text.is_empty() {
                self.perform(open.set_typing(false), cx);
            }
        }
    }

    fn perform(
        &self,
        work: impl Future<Output = Result<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = matrix::run(work);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                tracing::warn!("{error:#}");
                _ = this.update(cx, |_, cx| {
                    cx.emit(ConversationEvent::Problem(matrix::explain(&error)));
                });
            }
        })
        .detach();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else {
            return;
        };
        if self.is_at_start || self.search.is_some() {
            return;
        }
        self.is_loading = true;
        let loading = matrix::run(open.load_older());
        self.search = Some(cx.spawn(async move |this, cx| {
            let result = loading.await;
            _ = this.update(cx, |this, cx| {
                this.search = None;
                this.is_loading = false;
                match result {
                    Ok(is_at_start) => this.is_at_start |= is_at_start,
                    // Scrolling tries again, so there is no need to interrupt anyone.
                    Err(error) => tracing::warn!("no older messages: {error:#}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn mark_as_read(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.is_visible || !window.is_window_active() || !self.list.is_following_tail() {
            return;
        }
        let Some(open) = self.open.clone() else {
            return;
        };
        let newest = self
            .entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.kind {
                EntryKind::Message(message) => message.event_id.clone(),
                _ => None,
            });
        if newest.is_none() || newest == self.read {
            return;
        }
        self.read = newest;
        let is_private = !Preferences::of(cx).shares_typing;
        let work = matrix::run(open.mark_as_read(is_private));
        cx.spawn(async move |_, _| {
            if let Err(error) = work.await {
                tracing::warn!("not marked as read: {error:#}");
            }
        })
        .detach();
    }

    pub(super) fn is_newest_own(&self, message: &Message) -> bool {
        let newest = self
            .entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.kind {
                EntryKind::Message(message) if message.is_own => Some(&message.id),
                _ => None,
            });
        newest == Some(&message.id)
    }

    /// Whether the other side has seen this message of ours, in a conversation of two. An answer
    /// says so just as well as a receipt.
    pub(super) fn is_read(&self, message: &Message) -> bool {
        self.entries
            .iter()
            .rev()
            .map_while(|entry| match &entry.kind {
                EntryKind::Message(other) if other.id == message.id => None,
                EntryKind::Message(other) => Some(!other.is_own),
                _ => Some(false),
            })
            .any(|is_answer| is_answer)
            || !message.readers.is_empty()
    }

    pub(super) fn menu_is_for(&self, id: &TimelineEventItemId) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|(message, _)| message.id == *id)
            || self.picking.as_ref().is_some_and(
                |picking| matches!(&picking.recipient, Recipient::Message(other) if other == id),
            )
    }

    pub(super) fn is_highlighted(&self, message: &Message) -> bool {
        self.highlighted.is_some() && self.highlighted == message.event_id
    }

    pub(super) fn is_downloading(&self, key: &str) -> bool {
        self.downloads.contains(key)
    }

    // What messages can do.

    pub(super) fn open_menu(
        &mut self,
        message: Message,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.menu = Some((message, position));
        cx.notify();
    }

    pub(super) fn open_reactions(
        &mut self,
        id: TimelineEventItemId,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.pick_emoji(Recipient::Message(id), position, cx);
    }

    fn pick_emoji(
        &mut self,
        recipient: Recipient,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let picker = cx.new(|_| EmojiPicker::new());
        let window = cx.active_window();
        let subscription = cx.subscribe(&picker, move |this, _, Chosen(emoji), cx| {
            let emoji = *emoji;
            let Some(picking) = this.picking.take() else {
                return;
            };
            match picking.recipient {
                Recipient::Message(id) => this.react(id, emoji.to_owned(), cx),
                Recipient::Draft => {
                    let focus = this.focus.clone();
                    let Some(window) = window else { return };
                    cx.defer(move |cx| {
                        _ = window.update(cx, |_, window, cx| type_text(emoji, focus, window, cx));
                    });
                }
            }
            cx.notify();
        });
        self.picking = Some(Picking {
            recipient,
            position,
            picker,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn react(&mut self, id: TimelineEventItemId, key: String, cx: &mut Context<Self>) {
        if let Some(open) = self.open.clone() {
            self.perform(open.react(id, key), cx);
        }
    }

    pub(super) fn retry(&mut self, id: TimelineEventItemId, cx: &mut Context<Self>) {
        if let Some(open) = self.open.clone() {
            self.perform(open.retry(id), cx);
        }
    }

    pub(super) fn delete(&mut self, id: TimelineEventItemId, cx: &mut Context<Self>) {
        if let Some(open) = self.open.clone() {
            self.perform(open.delete(id), cx);
        }
    }

    pub(super) fn reply_to(
        &mut self,
        message: &Message,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.mode, Mode::Edit(_)) {
            self.set_text(String::new());
        }
        self.mode = Mode::Reply(message.clone());
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn edit(&mut self, message: &Message, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Text { plain, .. } = &message.body else {
            return;
        };
        // Names that are in there still mean the same people.
        self.mentions = self
            .details
            .members
            .iter()
            .filter(|member| plain.contains(&format!("@{}", member.name)))
            .map(|member| (member.name.clone(), member.id.clone()))
            .collect();
        self.set_text(plain.clone());
        self.attachments.clear();
        self.mode = Mode::Edit(message.clone());
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn download(&mut self, key: String, media: Media, cx: &mut Context<Self>) {
        if !self.downloads.insert(key.clone()) {
            return;
        }
        let account = self.account.clone();
        let work = matrix::run(async move {
            let bytes = account.fetch(media.source, None).await?;
            save_download(media.name, bytes).await
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            _ = this.update(cx, |this, cx| {
                this.downloads.remove(&key);
                cx.emit(match result {
                    Ok(path) => ConversationEvent::Saved(path),
                    Err(error) => ConversationEvent::Problem(matrix::explain(&error)),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn index_of(&self, id: &EventId) -> Option<usize> {
        self.entries.iter().position(|entry| {
            matches!(&entry.kind, EntryKind::Message(message) if message.event_id.as_deref() == Some(id))
        })
    }

    /// Scrolls to a message, which may be further up than what was loaded.
    pub(super) fn reveal(&mut self, id: &EventId, cx: &mut Context<Self>) {
        const ATTEMPTS: usize = 12;

        let id = id.to_owned();
        if self.show(&id, cx) {
            return;
        }
        let Some(open) = self.open.clone() else {
            return;
        };
        self.is_loading = true;
        self.search = Some(cx.spawn(async move |this, cx| {
            let mut is_found = false;
            for _ in 0..ATTEMPTS {
                let is_at_start = matrix::run(open.clone().load_older()).await.unwrap_or(true);
                // The messages come through a feed of their own.
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                is_found = this
                    .update(cx, |this, cx| this.show(&id, cx))
                    .unwrap_or(true);
                if is_found || is_at_start {
                    break;
                }
            }
            _ = this.update(cx, |this, cx| {
                this.search = None;
                this.is_loading = false;
                if !is_found {
                    cx.emit(ConversationEvent::Problem(
                        "That message is too far back.".into(),
                    ));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show(&mut self, id: &EventId, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.list.pause_following_tail();
        // Some of what came before stays visible, and nothing is below the toolbar.
        self.list.scroll_to(ListOffset {
            item_ix: index.saturating_sub(3),
            offset_in_item: px(0.),
        });
        self.highlighted = Some(id.to_owned());
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            _ = this.update(cx, |this, cx| {
                if this.highlighted.as_ref() == Some(&id) {
                    this.highlighted = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn scroll_to_end(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.missed = 0;
        self.list.set_follow_mode(FollowMode::Tail);
        self.list.scroll_to_end();
        self.mark_as_read(window, cx);
        cx.notify();
    }

    // Writing.

    fn set_text(&mut self, text: String) {
        self.text = text.into();
        self.generation += 1;
        self.suggestion = 0;
    }

    fn change_text(&mut self, text: &SharedString, cx: &mut Context<Self>) {
        self.text = text.clone();
        self.suggestion = 0;
        if Preferences::of(cx).shares_typing
            && !matches!(self.mode, Mode::Edit(_))
            && let Some(open) = self.open.clone()
        {
            let is_typing = !text.trim().is_empty();
            let work = matrix::run(open.set_typing(is_typing));
            // It doesn't matter if this fails.
            cx.spawn(async move |_, _| _ = work.await).detach();
        }
        cx.notify();
    }

    pub fn attach(&mut self, attachments: Vec<Attachment>, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Edit(_)) {
            self.cancel(cx);
        }
        self.attachments.extend(attachments);
        cx.notify();
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    this.attach(paths.into_iter().map(Attachment::File).collect(), cx);
                    this.focus.focus(window, cx);
                }
                Ok(Err(error)) => cx.emit(ConversationEvent::Problem(format!(
                    "Couldn’t open the file chooser. Drop files here instead. ({error})"
                ))),
                _ => {}
            });
        })
        .detach();
    }

    /// Takes files and pictures from the clipboard, and says whether there were any.
    fn paste(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let attachments: Vec<_> = item
            .into_entries()
            .flat_map(|entry| match entry {
                ClipboardEntry::Image(image) => {
                    let extension = image.format.mime_type().rsplit('/').next();
                    let extension = extension.unwrap_or("png").trim_end_matches("+xml");
                    vec![Attachment::Data {
                        name: format!("Pasted picture.{extension}"),
                        bytes: image.bytes,
                    }]
                }
                ClipboardEntry::ExternalPaths(paths) => paths
                    .paths()
                    .iter()
                    .filter(|path| path.is_file())
                    .map(|path| Attachment::File(path.clone()))
                    .collect(),
                ClipboardEntry::String(_) => Vec::new(),
            })
            .collect();
        if attachments.is_empty() {
            return false;
        }
        self.attach(attachments, cx);
        true
    }

    fn can_send(&self) -> bool {
        self.open.is_some() && self.has_draft()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else {
            return;
        };
        if !self.can_send() {
            return;
        }
        let text = self.text.trim().to_owned();
        let draft = Draft {
            text: text.clone(),
            mentions: std::mem::take(&mut self.mentions),
        };
        let attachments = std::mem::take(&mut self.attachments);
        self.set_text(String::new());
        self.dismissed = None;
        match std::mem::replace(&mut self.mode, Mode::New) {
            Mode::Edit(message) => {
                let is_changed =
                    !matches!(&message.body, Body::Text { plain, .. } if *plain == text);
                if is_changed {
                    self.perform(open.edit(message.id, draft), cx);
                }
            }
            mode => {
                let reply_to = match mode {
                    Mode::Reply(message) => message.event_id,
                    _ => None,
                };
                let has_caption = attachments.len() == 1 && !text.is_empty();
                let work = async move {
                    let mut reply_to = reply_to;
                    let caption = has_caption.then(|| text.clone());
                    for attachment in attachments {
                        open.clone()
                            .attach(attachment, caption.clone(), reply_to.take())
                            .await?;
                    }
                    if !has_caption && !text.is_empty() {
                        open.clone().send(draft, reply_to).await?;
                    }
                    _ = open.set_typing(false).await;
                    Ok(())
                };
                self.perform(work, cx);
                self.scroll_to_end(window, cx);
            }
        }
        cx.notify();
    }

    /// Gives up on what is being done, starting with the latest. Says whether there was anything.
    pub fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.picking.take().is_some() || self.menu.take().is_some() {
        } else if !self.suggestions().is_empty() {
            self.dismissed = Some(self.text.clone());
        } else if let Mode::Edit(_) = self.mode {
            self.mode = Mode::New;
            self.mentions.clear();
            self.set_text(String::new());
        } else if let Mode::Reply(_) = self.mode {
            self.mode = Mode::New;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn edit_newest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let newest = self
            .entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.kind {
                EntryKind::Message(message)
                    if message.is_own
                        && message.is_editable
                        && matches!(message.body, Body::Text { .. }) =>
                {
                    Some((**message).clone())
                }
                _ => None,
            });
        if let Some(message) = newest {
            self.edit(&message, window, cx);
        }
    }

    /// Where the name that is being typed starts, and who it may be.
    fn suggestions(&self) -> Vec<(Range<usize>, String, OwnedUserId)> {
        if self.dismissed.as_ref() == Some(&self.text) {
            return Vec::new();
        }
        let Some((start, search)) = typed_name(&self.text) else {
            return Vec::new();
        };
        let search = search.to_lowercase();
        self.details
            .members
            .iter()
            .filter(|member| member.id != self.account.user_id)
            .filter(|member| {
                member
                    .name
                    .to_lowercase()
                    .split(' ')
                    .any(|word| word.starts_with(&search))
                    || member.name.to_lowercase().starts_with(&search)
                    || member.id.localpart().starts_with(&search)
            })
            // It has been typed already.
            .filter(|member| member.name.to_lowercase() != search)
            .take(6)
            .map(|member| {
                (
                    start..self.text.len(),
                    member.name.clone(),
                    member.id.clone(),
                )
            })
            .collect()
    }

    fn mention(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((range, name, id)) = self.suggestions().into_iter().nth(index) else {
            return;
        };
        let mut text = self.text.to_string();
        text.replace_range(range, &format!("@{name} "));
        self.mentions.push((name, id));
        self.set_text(text);
        cx.notify();
    }

    fn composer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let is_plain = !modifiers.modified();
        let count = self.suggestions().len();
        match event.keystroke.key.as_str() {
            "enter" if !modifiers.shift && !modifiers.alt => {
                if count > 0 {
                    self.mention(self.suggestion, cx);
                } else {
                    self.send(window, cx);
                }
            }
            "tab" if is_plain && count > 0 => self.mention(self.suggestion, cx),
            "up" if is_plain && count > 0 => {
                self.suggestion = (self.suggestion + count - 1) % count;
            }
            "down" if is_plain && count > 0 => self.suggestion = (self.suggestion + 1) % count,
            "up" if is_plain && self.text.is_empty() && matches!(self.mode, Mode::New) => {
                self.edit_newest(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // How it all looks.

    fn header(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let room = &self.summary;
        let secondary = environment.secondary_label();
        let subtitle = match (&room.partner, &room.topic) {
            (Some(partner), _) if room.is_direct => partner.to_string(),
            (_, topic) => {
                let count = match room.members {
                    1 => "1 member".to_owned(),
                    count => format!("{count} members"),
                };
                match topic {
                    Some(topic) => format!("{count} · {}", topic.replace('\n', " ")),
                    None => count,
                }
            }
        };
        let title = div()
            .id("title")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(9.))
            .h(px(40.))
            .pl(px(5.))
            .pr(px(16.))
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Details")
            .child(avatar(
                room.partner
                    .as_ref()
                    .map_or(room.id.as_str(), |id| id.as_str()),
                &room.name,
                room.avatar.as_ref(),
                30.,
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .line_height(px(15.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().truncate().child(room.name.clone()))
                            .when(room.is_encrypted, |row| {
                                row.child(theme::LOCK.view().point_size(px(9.)).color(secondary))
                            })
                            .when(room.is_muted, |row| {
                                row.child(
                                    theme::BELL_OFF.view().point_size(px(10.)).color(secondary),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(secondary)
                            .child(subtitle),
                    ),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ConversationEvent::ToggleDetails)))
            .glass_effect(
                "title-glass",
                Glass::regular().interactive(),
                GlassShape::Capsule,
            )
            .rises(false);
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            // What scrolls below fades away.
            .child(div().absolute().inset_0().h(px(74.)).bg(linear_gradient(
                180.,
                linear_color_stop(theme::background(environment).opacity(0.8), 0.25),
                linear_color_stop(theme::background(environment).opacity(0.), 1.),
            )))
            .child(
                div().pl(self.insets.0).pr(self.insets.1).child(
                    Toolbar::new("conversation-toolbar")
                        .child(div().flex().min_w_0().flex_shrink(1.).child(title))
                        .spacer()
                        .item(Button::icon("details", "Details", theme::INFO).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ConversationEvent::ToggleDetails)),
                        ))
                        .window_buttons(!WindowButtons::ARE_LEADING && self.insets.1.is_zero()),
                ),
            )
    }

    /// How many lines the text needs in the field.
    fn line_count(&self, window: &Window) -> usize {
        let run = TextRun {
            len: self.text.len(),
            font: window.text_style().font(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_text(
                self.text.clone(),
                COMPOSER.font_size(),
                &[run],
                Some(self.field_width.get()),
                None,
            )
            .map_or(1, |lines| {
                lines
                    .iter()
                    .map(|line| line.wrap_boundaries().len() + 1)
                    .sum::<usize>()
            })
    }

    /// What is above the text while it is a reply or an edit.
    fn mode_bar(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (symbol, title, message) = match &self.mode {
            Mode::New => return None,
            Mode::Reply(message) => (
                theme::REPLY,
                format!("Reply to {}", message.sender.name),
                message,
            ),
            Mode::Edit(message) => (theme::COMPOSE, "Edit message".to_owned(), message),
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .pt(px(8.))
                .pl(px(13.))
                .pr(px(6.))
                .child(symbol.view().point_size(px(14.)).color(environment.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.5))
                        .line_height(px(15.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(environment.accent)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_color(environment.secondary_label())
                                .child(message.summary()),
                        ),
                )
                .child(
                    icon_button("cancel-mode", "Cancel", Symbol::CLOSE, 24.)
                        .label_color(environment.secondary_label())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel(cx);
                        })),
                ),
        )
    }

    fn attachment_row(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.attachments.is_empty() {
            return None;
        }
        Some(
            div()
                .id("attachments")
                .flex()
                .gap(px(8.))
                .pt(px(10.))
                .px(px(12.))
                .overflow_x_scroll()
                .children(self.attachments.iter().enumerate().map(|(index, item)| {
                    let preview = match item {
                        Attachment::File(path) if item.is_picture() => Some(img(path.clone())),
                        Attachment::Data { name, bytes } if item.is_picture() => {
                            let format = ImageFormat::from_mime_type(
                                mime_guess::from_path(name).first_or_octet_stream().as_ref(),
                            );
                            format.map(|format| {
                                img(Arc::new(Image::from_bytes(format, bytes.clone())))
                            })
                        }
                        _ => None,
                    };
                    let is_picture = preview.is_some();
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .h(px(62.))
                        .min_w(px(62.))
                        .max_w(px(200.))
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(12.))
                        .overflow_hidden()
                        .bg(environment.fill())
                        .map(|chip| match preview {
                            Some(preview) => chip.child(
                                preview
                                    .size(px(62.))
                                    .rounded(px(12.))
                                    .object_fit(ObjectFit::Cover),
                            ),
                            None => chip
                                .pl(px(12.))
                                .pr(px(34.))
                                .text_size(px(12.))
                                .child(
                                    theme::DOCUMENT
                                        .view()
                                        .point_size(px(18.))
                                        .color(environment.secondary_label()),
                                )
                                .child(div().min_w_0().truncate().child(item.name())),
                        })
                        .child(
                            div().absolute().top(px(4.)).right(px(4.)).child(
                                div()
                                    .id(("detach", index))
                                    .flex()
                                    .size(px(18.))
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .role(Role::Button)
                                    .aria_label("Remove")
                                    .bg(gpui::black().opacity(if is_picture { 0.6 } else { 0.45 }))
                                    .child(
                                        Symbol::CLOSE
                                            .view()
                                            .point_size(px(8.))
                                            .weight(FontWeight::BOLD)
                                            .color(gpui::white()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.attachments.remove(index);
                                        cx.notify();
                                    })),
                            ),
                        )
                })),
        )
    }

    fn suggestion_list(
        &self,
        environment: &Environment,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let suggestions = self.suggestions();
        if suggestions.is_empty() {
            return None;
        }
        let tint = theme::background(environment).opacity(0.7);
        Some(
            div()
                .occlude()
                .flex()
                .flex_col()
                .w(px(280.))
                .p(px(5.))
                .children(
                    suggestions
                        .into_iter()
                        .enumerate()
                        .map(|(index, (_, name, id))| {
                            let is_selected = index == self.suggestion;
                            let picture = self
                                .details
                                .members
                                .iter()
                                .find(|member| member.id == id)
                                .and_then(|member| member.avatar.clone());
                            div()
                                .id(("suggestion", index))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(32.))
                                .px(px(7.))
                                .rounded(px(10.))
                                .cursor_pointer()
                                .when(is_selected, |row| row.bg(environment.accent.opacity(0.22)))
                                .hover(|row| row.bg(environment.accent.opacity(0.14)))
                                .child(avatar(id.as_str(), &name, picture.as_ref(), 22., cx))
                                .child(
                                    div()
                                        .flex_none()
                                        .max_w(px(140.))
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(environment.secondary_label())
                                        .child(id.to_string()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.mention(index, cx);
                                    this.focus.focus(window, cx);
                                }))
                        }),
                )
                .glass_effect(
                    "suggestions",
                    Glass::regular().tint(tint),
                    GlassShape::RoundedRectangle(px(15.)),
                ),
        )
    }

    fn composer(
        &self,
        environment: &Environment,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        const PADDING: f32 = 10.;

        let line_height = COMPOSER.font_size() * 1.35;
        let lines = self.line_count(window).clamp(1, MAX_LINES);
        let height = (line_height * lines as f32).ceil();
        let field_width = self.field_width.clone();
        let is_edit = matches!(self.mode, Mode::Edit(_));
        let can_send = self.can_send();
        let secondary = environment.secondary_label();
        let tint = theme::background(environment).opacity(0.35);

        let field = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(height)
            .child(
                canvas(
                    move |bounds, window, _| {
                        if field_width.replace(bounds.size.width) != bounds.size.width {
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                TextField::new(("composer", self.generation), "Message", self.text.clone())
                    .placeholder(if is_edit {
                        "Edit message".to_owned()
                    } else if self.attachments.is_empty() {
                        format!("Message {}", self.summary.name)
                    } else {
                        "Add a caption".to_owned()
                    })
                    .control_size(COMPOSER)
                    .plain()
                    .multiline()
                    .track_focus(&self.focus)
                    .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                        this.change_text(text, cx);
                    })),
            );

        let bar =
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .children(self.mode_bar(environment, cx))
                .children(self.attachment_row(environment, cx))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(4.))
                        .pl(px(15.))
                        .pr(px(5.))
                        .child(div().flex_1().min_w_0().py(px(PADDING)).child(field))
                        .child(
                            div().flex_none().pb(px(5.)).child(
                                icon_button("emoji", "Emoji", theme::SMILE, 30.)
                                    .label_color(secondary)
                                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                                        this.pick_emoji(Recipient::Draft, event.position(), cx);
                                    })),
                            ),
                        )
                        .child(
                            div().flex_none().pb(px(5.)).child(
                                div()
                                    .id("send")
                                    .flex()
                                    .size(px(30.))
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .role(Role::Button)
                                    .aria_label(if is_edit { "Save" } else { "Send" })
                                    .bg(if can_send {
                                        environment.accent
                                    } else {
                                        environment.fill()
                                    })
                                    .child(
                                        if is_edit {
                                            Symbol::CHECKMARK
                                        } else {
                                            theme::SEND
                                        }
                                        .view()
                                        .point_size(px(14.))
                                        .weight(FontWeight::BOLD)
                                        .color(if can_send { gpui::white() } else { secondary }),
                                    )
                                    .when(can_send, |button| {
                                        button
                                            .cursor_pointer()
                                            .active(|button| button.opacity(0.7))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.send(window, cx);
                                                this.focus.focus(window, cx);
                                            }))
                                    }),
                            ),
                        ),
                )
                .glass_effect(
                    "composer-glass",
                    Glass::regular().tint(tint),
                    GlassShape::RoundedRectangle(px(20.)),
                );

        div()
            .id("composer-row")
            .occlude()
            .flex()
            .items_end()
            .gap(MARGIN)
            .capture_key_down(cx.listener(Self::composer_key))
            .capture_action(cx.listener(|this, _: &edit::Paste, _, cx| {
                if this.paste(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                Button::icon("attach", "Attach files", Symbol::PLUS)
                    .border_shape(ButtonBorderShape::Circle)
                    .frame(px(40.), px(40.))
                    .symbol_font(px(17.), FontWeight::NORMAL)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx))),
            )
            .child(div().flex_1().min_w_0().flex().flex_col().child(bar))
    }

    fn footer(
        &self,
        environment: &Environment,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let height = self.composer_height.clone();
        // The position is past the last entry when that is in view, as it always is in a short
        // conversation, even after scrolling up.
        let is_at_end = self.list.is_following_tail()
            || self.list.logical_scroll_top().item_ix >= self.entries.len();
        let is_away = !is_at_end && !self.entries.is_empty();
        let typing = typing_text(&self.typing);
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if height.replace(bounds.size.height) != bounds.size.height {
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().absolute().inset_0().bg(linear_gradient(
                0.,
                linear_color_stop(theme::background(environment).opacity(0.75), 0.),
                linear_color_stop(theme::background(environment).opacity(0.), 1.),
            )))
            .child(
                div()
                    .relative()
                    .pl(self.insets.0 + px(14.))
                    .pr(self.insets.1 + px(14.))
                    .pb(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .h(px(24.))
                            .pl(px(62.))
                            .text_size(px(11.))
                            .text_color(environment.secondary_label())
                            .children(typing.map(|text| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(dots("typing", environment.secondary_label()))
                                    .child(text)
                            })),
                    )
                    .child(self.composer(environment, window, cx)),
            )
            .children(self.suggestion_list(environment, cx).map(|list| {
                div()
                    .absolute()
                    .left(self.insets.0 + px(62.))
                    .bottom(self.composer_height.get() - px(16.))
                    .child(list)
            }))
            .when(is_away, |footer| {
                let missed = self.missed;
                footer.child(
                    div()
                        .absolute()
                        .right(self.insets.1 + px(18.))
                        .bottom(self.composer_height.get() - px(8.))
                        .child(
                            Button::icon("to-end", "Newest messages", theme::DOWN)
                                .border_shape(ButtonBorderShape::Circle)
                                .frame(px(36.), px(36.))
                                .symbol_font(px(14.), FontWeight::SEMIBOLD)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.scroll_to_end(window, cx);
                                })),
                        )
                        .when(missed > 0, |button| {
                            button.child(
                                div()
                                    .absolute()
                                    .top(px(-7.))
                                    .right(px(-3.))
                                    .min_w(px(18.))
                                    .h(px(18.))
                                    .px(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(environment.accent)
                                    .text_color(gpui::white())
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(missed.to_string()),
                            )
                        }),
                )
            })
    }

    fn message_menu(
        &self,
        message: &Message,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity();
        let act =
            move |message: &Message,
                  action: fn(&mut Self, &Message, &mut Window, &mut Context<Self>)| {
                let (view, message) = (view.clone(), message.clone());
                move |window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| action(this, &message, window, cx));
                }
            };
        let is_there = message.event_id.is_some() && !matches!(message.body, Body::Deleted);
        let mut menu = Menu::at("message-menu", position);
        if message.delivery == Delivery::Failed {
            menu = menu.item(
                "Try Again",
                false,
                Some(act(message, |this, message, _, cx| {
                    this.retry(message.id.clone(), cx);
                })),
            );
        }
        if message.can_be_replied_to && is_there {
            menu = menu.item(
                "Reply",
                false,
                Some(act(message, |this, message, window, cx| {
                    this.reply_to(message, window, cx);
                })),
            );
        }
        if is_there {
            let view = cx.entity();
            let id = message.id.clone();
            menu = menu.item(
                "React…",
                false,
                Some(move |_: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.open_reactions(id.clone(), position, cx);
                    });
                }),
            );
        }
        if message.is_editable && matches!(message.body, Body::Text { .. }) {
            menu = menu.item(
                "Edit",
                false,
                Some(act(message, |this, message, window, cx| {
                    this.edit(message, window, cx);
                })),
            );
        }
        if message.text().is_some() {
            menu = menu.item(
                "Copy Text",
                false,
                Some(act(message, |_, message, _, cx| {
                    if let Some(text) = message.text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                })),
            );
        }
        if message.media().is_some() {
            menu = menu.item(
                "Save to Downloads",
                false,
                Some(act(message, |this, message, _, cx| {
                    if let Some(media) = message.media() {
                        this.download(format!("{:?}", message.id), media.clone(), cx);
                    }
                })),
            );
        }
        if is_there {
            menu = menu.item(
                "Copy Link",
                false,
                Some(act(message, |this, message, _, cx| {
                    if let Some(id) = &message.event_id {
                        let link = this.summary.id.matrix_to_event_uri(id.clone());
                        cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
                    }
                })),
            );
        }
        let can_delete = !matches!(message.body, Body::Deleted)
            && (message.is_own || (is_there && self.details.can_delete));
        if can_delete {
            menu = menu.separator().item(
                "Delete",
                false,
                Some(act(message, |this, message, _, cx| {
                    this.delete(message.id.clone(), cx);
                })),
            );
        }
        let view = cx.entity();
        menu.on_dismiss(move |window, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                this.focus.focus(window, cx);
                cx.notify();
            });
        })
    }
}

/// Types text into the field with this focus, where the cursor is.
fn type_text(text: &'static str, focus: FocusHandle, window: &mut Window, cx: &mut App) {
    focus.focus(window, cx);
    window.refresh();
    // The field can only be typed into after it was painted with the focus.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            let keystroke = Keystroke {
                key: text.to_owned(),
                key_char: Some(text.to_owned()),
                ..Default::default()
            };
            window.dispatch_keystroke(keystroke, cx);
        });
    });
}

/// The name at the end of `text` that starts with an `@`, and where that is.
fn typed_name(text: &str) -> Option<(usize, &str)> {
    let start = text.rfind('@')?;
    let is_word = text[..start]
        .chars()
        .next_back()
        .is_none_or(|before| before.is_whitespace() || before == '(');
    let name = &text[start + 1..];
    let is_name = name.chars().count() <= 30
        && !name.contains('\n')
        && !name.ends_with(' ')
        && name.split(' ').count() <= 2;
    (is_word && is_name).then_some((start, name))
}

fn typing_text(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => format!("{one} is typing"),
        [one, two] => format!("{one} and {two} are typing"),
        _ => "Several people are typing".into(),
    })
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let secondary = environment.secondary_label();
        let bottom = self.composer_height.get();
        let is_waiting = !self.has_entries && self.problem.is_none();
        let picker = self.picking.as_ref().map(|picking| {
            let view = cx.entity();
            popover(
                "emoji-picker",
                picking.position,
                match picking.recipient {
                    Recipient::Draft => Anchor::BottomRight,
                    Recipient::Message(_) => Anchor::TopLeft,
                },
                picking.picker.clone(),
                move |_, cx| {
                    view.update(cx, |this, cx| {
                        this.picking = None;
                        cx.notify();
                    });
                },
                window,
                cx,
            )
        });
        let menu = self
            .menu
            .clone()
            .map(|(message, position)| self.message_menu(&message, position, cx));
        let accent = environment.accent;
        div()
            .id("conversation")
            .relative()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent.opacity(0.12)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let files = paths.paths().iter().filter(|path| path.is_file());
                this.attach(files.cloned().map(Attachment::File).collect(), cx);
                this.focus.focus(window, cx);
            }))
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, index: usize, window, cx| this.entry(index, window, cx)),
                )
                .size_full()
                .pt(px(60.))
                .pb(bottom)
                .pl(self.insets.0)
                .pr(self.insets.1),
            )
            .when(is_waiting, |view| {
                view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pl(self.insets.0)
                        .pr(self.insets.1)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(dots("opening", secondary)),
                )
            })
            .when_some(self.problem.clone(), |view, problem| {
                view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pl(self.insets.0)
                        .pr(self.insets.1)
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(secondary)
                        .child(problem)
                        .child(Button::new("retry-open", "Try Again").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.start(window, cx);
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(self.header(&environment, cx))
            .when(
                self.is_loading && self.has_entries && !self.is_at_start,
                |view| {
                    view.child(
                        div()
                            .absolute()
                            .top(px(62.))
                            .left(self.insets.0)
                            .right(self.insets.1)
                            .flex()
                            .justify_center()
                            .child(dots("older", secondary)),
                    )
                },
            )
            .child(self.footer(&environment, window, cx))
            .children(menu)
            .children(picker)
    }
}

#[cfg(test)]
mod tests {
    use super::{typed_name, typing_text};

    #[test]
    fn names_are_found_while_typed() {
        assert_eq!(typed_name("Hi @ad"), Some((3, "ad")));
        assert_eq!(typed_name("@"), Some((0, "")));
        assert_eq!(typed_name("@Ada Lo"), Some((0, "Ada Lo")));
        assert_eq!(typed_name("@Ada "), None);
        assert_eq!(typed_name("me@example.org"), None);
        assert_eq!(typed_name("Hello"), None);
    }

    #[test]
    fn says_who_is_typing() {
        let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(typing_text(&[]), None);
        assert_eq!(typing_text(&names(&["Ada"])).unwrap(), "Ada is typing");
        assert_eq!(
            typing_text(&names(&["Ada", "Ben"])).unwrap(),
            "Ada and Ben are typing"
        );
        assert_eq!(
            typing_text(&names(&["Ada", "Ben", "Cleo"])).unwrap(),
            "Several people are typing"
        );
    }
}
