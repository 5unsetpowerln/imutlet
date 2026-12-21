//! The dialog that shows what ssh asks while the vault connects.

use gpui::{AppContext, ClickEvent, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div, px};

use super::Workspace;
use super::files::{Overlay, modal};
use crate::askpass::Question;
use crate::theme::{self, color};
use crate::ui::text_input::{TextInput, TextInputEvent};

pub(super) struct AskDialog {
    prompt: String,
    input: Entity<TextInput>,
    reply: Option<futures::channel::oneshot::Sender<Option<String>>>,
    _subscription: Subscription,
}

impl Workspace {
    /// Shows a question from ssh, after the one shown now if there is one.
    pub(super) fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Ask(_))) {
            self.questions.push_back(question);
            return;
        }
        // A password or a passphrase is hidden; a yes-or-no question is not.
        let secret = !question.prompt.contains("yes/no");
        let input = cx.new(|cx| {
            let mut input = TextInput::new(if secret { "" } else { "yes or no" }, cx);
            input.set_masked(secret);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Confirm { .. } => this.answer(true, window, cx),
            TextInputEvent::Cancel => this.answer(false, window, cx),
            _ => {}
        });
        window.focus(&input.focus_handle(cx), cx);
        self.overlay = Some(Overlay::Ask(AskDialog {
            prompt: question.prompt.trim().to_string(),
            input,
            reply: Some(question.reply),
            _subscription: subscription,
        }));
        cx.notify();
    }

    /// Gives ssh what was typed, or tells it the user would not answer.
    fn answer(&mut self, give: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Overlay::Ask(mut dialog)) = self.overlay.take() {
            let text = dialog.input.read(cx).text().to_string();
            if let Some(reply) = dialog.reply.take() {
                let _ = reply.send(give.then_some(text));
            }
        }
        match self.questions.pop_front() {
            Some(next) => self.ask(next, window, cx),
            None => self.restore_focus(window, cx),
        }
        cx.notify();
    }

    pub(super) fn render_ask(&self, dialog: &AskDialog, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(4.))
                .rounded(px(4.))
                .text_size(px(13.))
                .cursor_pointer()
                .border_1()
                .border_color(color(theme::BORDER))
                .hover(|style| style.bg(color(theme::SURFACE)))
                .child(label)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(13.)).text_color(color(theme::MUTED)).child(format!("ssh asks, for {}:", self.label)))
            .child(div().text_size(px(13.)).whitespace_normal().children(dialog.prompt.lines().map(|line| div().child(line.to_string()))))
            .child(dialog.input.clone())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("ask-cancel", "Cancel").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.answer(false, window, cx))))
                    .child(button("ask-ok", "OK").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.answer(true, window, cx)))),
            );
        modal(body, cx)
    }
}
