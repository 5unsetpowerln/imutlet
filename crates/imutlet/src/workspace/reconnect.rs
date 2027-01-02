//! What the window does when the connection to its vault is lost: a dialog that
//! says so, and connecting to the same vault again.

use std::sync::Arc;

use gpui::{ClickEvent, Context, FocusHandle, Window, div, prelude::*, px};
use imutlet_remote::{Error, Fs};

use super::files::{button, modal};
use super::{Workspace, walk};
use crate::theme::{self, color};
use crate::ui::text_input::{Cancel, Confirm};

/// A lost connection, and how connecting again goes.
pub(super) struct Lost {
    reason: String,
    reconnecting: bool,
    /// Why the last try to connect again failed.
    error: Option<String>,
    /// Hidden with Escape; the palette's "Reconnect to the vault" still connects.
    hidden: bool,
    focus_handle: FocusHandle,
}

impl Workspace {
    /// The connection numbered `connection` was lost, for `reason`.
    pub(super) fn lose(&mut self, connection: u64, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        if connection != self.connection || self.lost.is_some() {
            return;
        }
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        self.lost = Some(Lost { reason, reconnecting: false, error: None, hidden: false, focus_handle });
        self.status = Some(format!("Disconnected from {}", self.location.label()));
        cx.notify();
    }

    /// Connects to the vault again, in this window, as it was connected before.
    pub(super) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lost) = self.lost.as_mut() else {
            return;
        };
        if lost.reconnecting {
            return;
        }
        lost.reconnecting = true;
        lost.error = None;
        lost.hidden = false;
        window.focus(&lost.focus_handle, cx);
        self.status = Some(format!("Reconnecting to {}...", self.location.label()));
        self.connect(None, window, cx);
        cx.notify();
    }

    pub(super) fn failed_to_reconnect(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost.as_mut() {
            lost.reconnecting = false;
            lost.error = Some(error);
            lost.hidden = false;
        }
        self.status = Some(format!("Disconnected from {}", self.location.label()));
        cx.notify();
    }

    /// Takes the new connection, and catches up with what changed while there was
    /// none: the folders shown, the files and notes of the vault, the open notes,
    /// and the edits made meanwhile, which are saved now.
    pub(super) fn reconnected(&mut self, fs: Arc<dyn Fs>, watching: Option<Error>, cx: &mut Context<Self>) {
        self.fs = Some(fs);
        self.lost = None;
        self.refocus = true;
        self.status = watching.map(|error| format!("Changes made elsewhere will not show: {error}"));
        let dirs: Vec<String> = self.listings.keys().cloned().collect();
        for dir in dirs {
            self.load_dir(dir, cx);
        }
        self.load_vault_settings(cx);
        self.run(cx, walk, move |this, files, cx| {
            this.index.clear();
            for path in files {
                this.index_file(path);
            }
            this.fill_cache(cx);
            cx.notify();
        })
        .detach();
        let open: Vec<String> = self.tabs().filter_map(|tab| tab.note.as_ref().map(|note| note.path.clone())).collect();
        self.reload_changed(&open, cx);
        let ids: Vec<usize> = self.tabs().filter(|tab| tab.note.is_some()).map(|tab| tab.id).collect();
        for id in ids {
            self.save(id, false, cx);
        }
        cx.notify();
    }

    fn hide_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost.as_mut() {
            lost.hidden = true;
            self.status = Some(format!(
                "Disconnected from {}. \"Reconnect to the vault\" in the command palette connects again.",
                self.location.label()
            ));
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    /// The dialog over the window while the connection is lost.
    pub(super) fn render_lost(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let lost = self.lost.as_ref().filter(|lost| !lost.hidden)?;
        let muted = |text: String| div().text_size(px(12.)).text_color(color(theme::MUTED)).child(text);
        let reconnect = if lost.reconnecting { "Reconnecting..." } else { "Reconnect" };
        let buttons = div()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(8.))
            .child(button("close-window", "Close Window", theme::BORDER).on_click(cx.listener(
                |_, _: &ClickEvent, window, _| window.remove_window(),
            )))
            .child(button("reconnect", reconnect, theme::BORDER).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.reconnect(window, cx)
            })));
        let body = div()
            .key_context("Dialog")
            .track_focus(&lost.focus_handle)
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.reconnect(window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.hide_lost(window, cx)))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(15.)).child("Disconnected"))
            .child(div().text_size(px(13.)).child(format!("The connection to {} was lost.", self.location.label())))
            .child(muted(lost.reason.clone()))
            .child(muted("Edits not saved yet stay in this window, and are saved once it is connected again.".to_string()))
            .children(lost.error.clone().map(|error| {
                div().text_size(px(12.)).text_color(color(theme::ERROR)).child(format!("Could not reconnect: {error}"))
            }))
            .child(buttons);
        Some(modal(body, cx).into_any_element())
    }
}
