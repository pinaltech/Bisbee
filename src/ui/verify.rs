//! Comparing emojis, to be sure who is on the other side.

use super::{
    theme,
    widgets::{dots, sheet_title},
};
use crate::matrix::{
    self,
    account::Account,
    verification::{Progress, Step},
};
use havasu_ui::{gpui::*, prelude::*};
use matrix_sdk::encryption::verification::{SasVerification, VerificationRequest};

/// Told when the sheet can go away.
pub struct Closed;

pub struct Verify {
    request: VerificationRequest,
    name: String,
    step: Step,
    sas: Option<SasVerification>,
    _work: Task<()>,
}

impl EventEmitter<Closed> for Verify {}

impl Verify {
    pub fn new(
        account: Account,
        request: VerificationRequest,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut feed = account.watch_verification(request.clone());
        let work = cx.spawn(async move |this, cx| {
            while let Some(progress) = feed.next().await {
                let result = this.update(cx, |this, cx| {
                    match progress {
                        Progress::Step(step) => this.step = step,
                        Progress::Comparing(sas) => {
                            this.sas = Some(sas);
                            this.step = Step::Preparing;
                        }
                    }
                    cx.notify();
                });
                if result.is_err() {
                    return;
                }
            }
        });
        Self {
            step: if request.we_started() {
                Step::Waiting
            } else {
                Step::Asked
            },
            request,
            name,
            sas: None,
            _work: work,
        }
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Preparing;
        let request = self.request.clone();
        self.perform(async move { Ok(request.accept().await?) }, cx);
    }

    fn answer(&mut self, is_match: bool, cx: &mut Context<Self>) {
        let Some(sas) = self.sas.clone() else { return };
        self.step = Step::Confirming;
        self.perform(
            async move {
                if is_match {
                    sas.confirm().await?;
                } else {
                    sas.mismatch().await?;
                }
                Ok(())
            },
            cx,
        );
    }

    /// Ends it, unless it is over already.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.step, Step::Done | Step::Cancelled(_)) {
            let request = self.request.clone();
            let work = matrix::run(async move { Ok(request.cancel().await?) });
            cx.spawn(async move |_, _| _ = work.await).detach();
        }
        cx.emit(Closed);
    }

    fn perform(
        &self,
        work: impl Future<Output = anyhow::Result<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = matrix::run(work);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                _ = this.update(cx, |this, cx| {
                    this.step = Step::Cancelled(matrix::explain(&error));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for Verify {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = Environment::of(window, cx);
        let secondary = environment.secondary_label();
        let is_own = self.request.is_self_verification();
        let name = &self.name;
        let (title, text) = match &self.step {
            Step::Waiting if is_own => (
                "Verify This Device",
                "Open Bisbee or another Matrix app on a device where you are signed in, and accept \
                 the request there."
                    .to_owned(),
            ),
            Step::Waiting => (
                "Waiting for an Answer",
                format!("{name} has to accept the request on their side."),
            ),
            Step::Asked if is_own => (
                "Verify Your Other Device?",
                "Another device wants to be sure that it is really you. Accept if you have just \
                 signed in there."
                    .to_owned(),
            ),
            Step::Asked => (
                "Verify Each Other?",
                format!("{name} wants to be sure that nobody is listening in."),
            ),
            Step::Preparing => ("Getting Ready", "This takes a moment.".to_owned()),
            Step::Compare(_) => (
                "Compare the Emojis",
                if is_own {
                    "Both devices should show the same ones, in the same order.".to_owned()
                } else {
                    format!("Ask {name}, in person or on a call, whether they see the same ones.")
                },
            ),
            Step::Confirming => (
                "Almost Done",
                "The other side has to confirm it, too.".to_owned(),
            ),
            Step::Done if is_own => ("Verified", "Your devices trust each other.".to_owned()),
            Step::Done => (
                "Verified",
                format!("Your conversations with {name} are secure."),
            ),
            Step::Cancelled(reason) => (
                "Not Verified",
                format!("The verification ended: {}", reason.trim_end_matches('.')),
            ),
        };
        let (symbol, color) = match self.step {
            Step::Done => (theme::SHIELD, theme::green(&environment)),
            Step::Cancelled(_) => (theme::WARNING, theme::red(&environment)),
            _ => (theme::SHIELD, environment.accent),
        };
        let buttons = div().flex().justify_center().gap(px(10.)).pt(px(6.));
        let large = |id: &'static str, title: &'static str| {
            Button::new(id, title).control_size(ControlSize::Large)
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .p(px(28.))
            .child(symbol.view().point_size(px(44.)).color(color))
            .child(sheet_title(title))
            .child(
                div()
                    .text_center()
                    .line_height(px(18.))
                    .text_color(secondary)
                    .child(text),
            )
            .when_some(
                match &self.step {
                    Step::Compare(emojis) => Some(emojis.clone()),
                    _ => None,
                },
                |view, emojis| {
                    view.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(8.))
                            .py(px(6.))
                            .children(emojis.into_iter().map(|(emoji, name)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(3.))
                                    .w(px(84.))
                                    .h(px(78.))
                                    .rounded(px(16.))
                                    .bg(environment.fill().opacity(0.6))
                                    .child(
                                        div().text_size(px(32.)).line_height(px(40.)).child(emoji),
                                    )
                                    .child(
                                        div().text_size(px(11.)).text_color(secondary).child(name),
                                    )
                            })),
                    )
                },
            )
            .child(match self.step {
                Step::Asked => buttons
                    .child(
                        large("decline", "Decline")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        large("accept", "Accept")
                            .button_style(ButtonStyle::GlassProminent)
                            .on_click(cx.listener(|this, _, _, cx| this.accept(cx))),
                    ),
                Step::Compare(_) => buttons
                    .child(
                        large("mismatch", "They Don’t Match")
                            .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
                    )
                    .child(
                        large("match", "They Match")
                            .button_style(ButtonStyle::GlassProminent)
                            .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
                    ),
                Step::Done | Step::Cancelled(_) => buttons.child(
                    large("done", "Done")
                        .button_style(ButtonStyle::GlassProminent)
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                ),
                Step::Waiting | Step::Preparing | Step::Confirming => buttons
                    .flex_col()
                    .items_center()
                    .child(dots("verifying", secondary))
                    .child(
                        large("cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            })
    }
}
