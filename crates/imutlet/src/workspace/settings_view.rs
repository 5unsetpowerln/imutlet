//! The settings dialog (Ctrl+,): the app's appearance, kept on this computer, and
//! the vault's daily note and template settings, kept in the vault.

use gpui::{AnyElement, ClickEvent, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px};

use super::Workspace;
use super::files::{Overlay, modal};
use crate::settings::AppSettings;
use crate::theme::{self, color};
use crate::ui::{TextInput, TextInputEvent};

pub(super) struct SettingsDialog {
    daily_folder: Entity<TextInput>,
    daily_format: Entity<TextInput>,
    daily_template: Entity<TextInput>,
    template_folder: Entity<TextInput>,
    /// The page listing the hotkeys, while it is open.
    pub hotkeys: Option<super::hotkeys::HotkeysPage>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.vault_settings.clone();
        let mut subscriptions = Vec::new();
        let mut field = |placeholder: &str, text: &str, cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(placeholder.to_string(), cx);
                input.set_text(text, text.len()..text.len(), cx);
                input
            });
            subscriptions.push(cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Confirm { .. } | TextInputEvent::Cancel) {
                    this.close_settings(window, cx);
                }
            }));
            input
        };
        let daily_folder = field("The vault's root", &vault.daily_folder, cx);
        let daily_format = field("YYYY-MM-DD", &vault.daily_format, cx);
        let daily_template = field("None", &vault.daily_template, cx);
        let template_folder = field("Templates", &vault.template_folder, cx);
        window.focus(&daily_folder.focus_handle(cx), cx);
        self.overlay = Some(Overlay::Settings(SettingsDialog {
            daily_folder,
            daily_format,
            daily_template,
            template_folder,
            hotkeys: None,
            _subscriptions: subscriptions,
        }));
        cx.notify();
    }

    /// Keeps the vault's settings typed in the dialog, and closes it.
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Overlay::Settings(dialog)) = self.overlay.take() else {
            return;
        };
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().trim_matches('/').to_string();
        let mut vault = self.vault_settings.clone();
        vault.daily_folder = text(&dialog.daily_folder);
        vault.daily_format = Some(text(&dialog.daily_format)).filter(|format| !format.is_empty()).unwrap_or_else(|| "YYYY-MM-DD".into());
        vault.daily_template = text(&dialog.daily_template).trim_end_matches(".md").to_string();
        vault.template_folder = text(&dialog.template_folder);
        if vault != self.vault_settings {
            self.vault_settings = vault;
            self.save_vault_settings(cx);
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    /// Changes the app's settings, applies them at once and keeps them.
    fn change_app_settings(&mut self, change: impl FnOnce(&mut AppSettings), window: &mut Window, cx: &mut Context<Self>) {
        change(&mut self.app_settings);
        let applied = self.app_settings.apply();
        if let Err(error) = applied.and_then(|()| self.app_settings.save()) {
            self.status = Some(format!("Settings were not saved: {error}"));
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn render_settings(&self, dialog: &SettingsDialog, cx: &mut Context<Self>) -> AnyElement {
        if let Some(page) = &dialog.hotkeys {
            return modal(self.render_hotkeys(page, cx), cx).into_any_element();
        }
        let heading = |text: &'static str| div().pt(px(10.)).pb(px(4.)).text_size(px(12.)).text_color(color(theme::MUTED)).child(text);
        let row = |label: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .py(px(4.))
                .child(div().text_size(px(13.)).child(label))
                .child(control)
        };
        let choice = |id: gpui::ElementId, label: gpui::SharedString, active: bool| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(3.))
                .rounded(px(4.))
                .text_size(px(13.))
                .cursor_pointer()
                .border_1()
                .border_color(color(theme::BORDER))
                .when(active, |style| style.bg(color(theme::BORDER)))
                .hover(|style| style.bg(color(theme::SURFACE)))
                .child(label)
        };
        // Every theme that can be chosen, read again each time the page is drawn so that
        // a theme file just added or changed is there.
        let (themes, errors) = theme::themes();
        let shown = theme::current().name.clone();
        let folder = theme::themes_dir().map_or_else(|| "no settings folder on this system".to_string(), |dir| dir.display().to_string());
        // The themes take a block of their own under their label, as there can be many.
        let theme_control = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .py(px(4.))
            .child(div().text_size(px(13.)).child("Theme"))
            .child(div().w_full().flex().flex_row().flex_wrap().gap(px(4.)).children(themes.iter().map(|choosable| {
                let name = choosable.name.clone();
                choice(gpui::ElementId::Name(format!("theme-{name}").into()), name.clone().into(), name == shown).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        let name = name.clone();
                        this.change_app_settings(move |settings| settings.theme = name, window, cx)
                    },
                ))
            })))
            .child(div().w_full().text_size(px(12.)).text_color(color(theme::MUTED)).child(format!("Theme files: {folder}")))
            .children(errors.into_iter().map(|error| div().w_full().text_size(px(12.)).text_color(color(theme::ERROR)).child(error)))
            .into_any_element();
        let size = self.app_settings.font_size;
        let size_control = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .child(choice("font-smaller".into(), "\u{2212}".into(), false).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.change_app_settings(|settings| settings.font_size = (settings.font_size - 1.).max(10.), window, cx)
            })))
            .child(div().w(px(36.)).flex().justify_center().text_size(px(13.)).child(format!("{size}")))
            .child(choice("font-larger".into(), "+".into(), false).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.change_app_settings(|settings| settings.font_size = (settings.font_size + 1.).min(32.), window, cx)
            })))
            .into_any_element();
        let bar = self.app_settings.scroll_bar_size;
        let (thinnest, thickest) = crate::settings::SCROLL_BAR_SIZES;
        let bar_control = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .child(choice("scroll-bar-thinner".into(), "\u{2212}".into(), false).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.change_app_settings(|settings| settings.scroll_bar_size = (settings.scroll_bar_size - 2.).max(thinnest), window, cx)
            })))
            .child(div().w(px(36.)).flex().justify_center().text_size(px(13.)).child(format!("{bar}")))
            .child(choice("scroll-bar-thicker".into(), "+".into(), false).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.change_app_settings(|settings| settings.scroll_bar_size = (settings.scroll_bar_size + 2.).min(thickest), window, cx)
            })))
            .into_any_element();
        let input = |input: &Entity<TextInput>| div().w(px(220.)).child(input.clone()).into_any_element();
        let body = div()
            .flex()
            .flex_col()
            .child(div().text_size(px(15.)).child("Settings"))
            .child(heading("Appearance (this computer)"))
            .child(theme_control)
            .child(row("Font size", size_control))
            .child(row("Scroll bar size", bar_control))
            .child(heading("Keys (this computer)"))
            .child(row(
                "Hotkeys",
                choice("open-hotkeys".into(), "Edit...".into(), false)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_hotkeys(window, cx)))
                    .into_any_element(),
            ))
            .child(heading("Daily notes (this vault)"))
            .child(row("Folder", input(&dialog.daily_folder)))
            .child(row("Date format", input(&dialog.daily_format)))
            .child(row("Template", input(&dialog.daily_template)))
            .child(heading("Templates (this vault)"))
            .child(row("Folder", input(&dialog.template_folder)))
            .child(
                div().flex().flex_row().justify_end().pt(px(12.)).child(
                    choice("settings-done".into(), "Done".into(), true)
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_settings(window, cx))),
                ),
            );
        modal(body, cx).into_any_element()
    }
}
