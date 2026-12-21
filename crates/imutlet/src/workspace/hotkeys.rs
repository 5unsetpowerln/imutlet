//! Hotkeys set for commands in the app's settings, bound over the default keys, and
//! the page of the settings dialog that sets them.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    Action, App, AppContext, ClickEvent, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, KeyBindingContextPredicate, KeyDownEvent,
    NoAction, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};

use super::Workspace;
use super::files::Overlay;
use super::picker::commands;
use crate::theme::{self, color};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// The page of the settings dialog that lists the commands with their hotkeys.
pub(super) struct HotkeysPage {
    filter: gpui::Entity<TextInput>,
    /// The command waiting for its new keys.
    capturing: Option<String>,
    focus_handle: FocusHandle,
    _subscription: Subscription,
}

/// Binds the hotkeys set in the settings over the defaults: a command's default keys
/// give way, then its own are bound, in the editor's context for editor commands. An
/// empty one leaves the command without keys.
pub fn apply_hotkeys(hotkeys: &BTreeMap<String, String>, cx: &mut App) {
    let os = cx.platform_info().os;
    let commands = commands();
    let mut bindings = Vec::new();
    for (name, keys) in hotkeys {
        let Some((_, action)) = commands.iter().find(|(_, action)| action.name() == name) else {
            continue;
        };
        let defaults: Vec<(String, Option<Rc<KeyBindingContextPredicate>>)> = cx
            .key_bindings()
            .borrow()
            .bindings_for_action(action.as_ref())
            .map(|binding| {
                let keys = binding.keystrokes().iter().map(|keystroke| keystroke.inner().unparse(os)).collect::<Vec<_>>().join(" ");
                (keys, binding.predicate())
            })
            .collect();
        for (keys, predicate) in defaults {
            bindings.extend(KeyBinding::load(&keys, Box::new(NoAction), predicate, false, None, cx).ok());
        }
        if keys.trim().is_empty() {
            continue;
        }
        let context = name
            .starts_with("editor::")
            .then(|| KeyBindingContextPredicate::parse("Editor").ok())
            .flatten()
            .map(Rc::new);
        bindings.extend(KeyBinding::load(keys, action.boxed_clone(), context, false, None, cx).ok());
    }
    cx.bind_keys(bindings);
}

/// The keys a command has now, as shown to the user.
fn keys_of(action: &dyn Action, cx: &App) -> String {
    let os = cx.platform_info().os;
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let shown = keymap
        .bindings_for_action(action)
        .last()
        .map(|binding| binding.keystrokes().iter().map(|keystroke| keystroke.display(os).to_string()).collect::<Vec<_>>().join(" "));
    shown.unwrap_or_default()
}

impl Workspace {
    pub(super) fn open_hotkeys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = cx.new(|cx| TextInput::new("Filter commands", cx));
        let subscription = cx.subscribe_in(&filter, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Cancel => this.close_hotkeys(window, cx),
            _ => cx.notify(),
        });
        window.focus(&filter.focus_handle(cx), cx);
        let page = HotkeysPage { filter, capturing: None, focus_handle: cx.focus_handle(), _subscription: subscription };
        if let Some(Overlay::Settings(dialog)) = &mut self.overlay {
            dialog.hotkeys = Some(page);
        }
        cx.notify();
    }

    fn close_hotkeys(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Overlay::Settings(dialog)) = &mut self.overlay {
            dialog.hotkeys = None;
        }
        cx.notify();
    }

    fn page(&mut self) -> Option<&mut HotkeysPage> {
        match &mut self.overlay {
            Some(Overlay::Settings(dialog)) => dialog.hotkeys.as_mut(),
            _ => None,
        }
    }

    /// Sets a command's hotkeys, or puts its default ones back with `None`, and binds
    /// every key again.
    fn set_hotkey(&mut self, name: String, keys: Option<String>, cx: &mut Context<Self>) {
        match keys {
            Some(keys) => self.app_settings.hotkeys.insert(name, keys),
            None => self.app_settings.hotkeys.remove(&name),
        };
        if let Err(error) = self.app_settings.save() {
            self.status = Some(format!("Settings were not saved: {error}"));
        }
        crate::bind_all_keys(cx);
        cx.notify();
    }

    /// Takes the keys pressed while a command waits for its hotkey.
    fn capture_hotkey(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page() else {
            return;
        };
        let Some(name) = page.capturing.take() else {
            return;
        };
        cx.stop_propagation();
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            cx.notify();
            return;
        }
        if matches!(key, "shift" | "control" | "ctrl" | "alt" | "platform" | "cmd" | "super" | "function" | "fn") {
            page.capturing = Some(name);
            return;
        }
        let keys = event.keystroke.unparse(cx.platform_info().os);
        self.set_hotkey(name, Some(keys), cx);
    }

    pub(super) fn render_hotkeys(&self, page: &HotkeysPage, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: SharedString, label: &'static str| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .border_1()
                .border_color(color(theme::BORDER))
                .hover(|style| style.bg(color(theme::SURFACE)))
                .child(label)
        };
        let query = page.filter.read(cx).text().to_lowercase();
        let rows: Vec<_> = commands()
            .into_iter()
            .filter(|(label, _)| label.to_lowercase().contains(&query))
            .map(|(label, action)| {
                let name = action.name().to_string();
                let custom = self.app_settings.hotkeys.get(&name).cloned();
                let waiting = page.capturing.as_deref() == Some(name.as_str());
                let shown = if waiting {
                    "Press the keys...".to_string()
                } else {
                    custom.clone().map(|keys| if keys.is_empty() { "none".into() } else { keys }).unwrap_or_else(|| keys_of(action.as_ref(), cx))
                };
                let set_name = name.clone();
                let reset_name = name.clone();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .py(px(3.))
                    .child(div().text_size(px(13.)).child(label))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color(if waiting || custom.is_some() { theme::ACCENT } else { theme::MUTED }))
                                    .child(shown),
                            )
                            .child(button(format!("set-{name}").into(), "Set").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let name = set_name.clone();
                                if let Some(page) = this.page() {
                                    page.capturing = Some(name);
                                    let focus = page.focus_handle.clone();
                                    window.focus(&focus, cx);
                                }
                                cx.notify();
                            })))
                            .when(custom.is_some(), |row| {
                                row.child(button(format!("reset-{name}").into(), "Reset").on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| this.set_hotkey(reset_name.clone(), None, cx),
                                )))
                            }),
                    )
            })
            .collect();
        div()
            .track_focus(&page.focus_handle)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.capture_hotkey(event, window, cx)))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(15.)).child("Hotkeys"))
            .child(page.filter.clone())
            .child(div().id("hotkey-list").h(px(320.)).overflow_y_scroll().children(rows))
            .child(
                div().flex().flex_row().justify_end().child(
                    button("hotkeys-back".into(), "Back").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_hotkeys(window, cx))),
                ),
            )
    }
}
