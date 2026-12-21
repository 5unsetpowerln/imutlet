//! Bookmarks: notes and folders starred to find again, listed in the
//! left sidebar and kept in the vault's settings, following moves and deletes.

use gpui::{ClickEvent, Context, div, prelude::*, px};

use super::daily::SETTINGS_PATH;
use super::files::inside;
use super::tabs::OpenIn;
use super::{SidebarMode, Workspace, parent};
use crate::theme::{self, color};

impl Workspace {
    pub(super) fn save_vault_settings(&mut self, cx: &mut Context<Self>) {
        let Ok(bytes) = serde_json::to_vec_pretty(&self.vault_settings) else {
            return;
        };
        let job = move |fs: &dyn imutlet_remote::Fs| {
            if fs.stat(parent(SETTINGS_PATH))?.is_none() {
                fs.create_dir(parent(SETTINGS_PATH))?;
            }
            fs.write(SETTINGS_PATH, &bytes, None).map(drop)
        };
        self.run(cx, job, |this, result, cx| {
            if let Err(error) = result {
                this.status = Some(format!("Settings were not saved: {error}"));
                cx.notify();
            }
        })
        .detach();
    }

    /// Adds a note or folder to the bookmarks, or takes it out.
    pub(super) fn toggle_bookmark(&mut self, path: String, cx: &mut Context<Self>) {
        let bookmarks = &mut self.vault_settings.bookmarks;
        match bookmarks.iter().position(|bookmark| *bookmark == path) {
            Some(index) => {
                bookmarks.remove(index);
                self.status = Some(format!("Removed {path} from the bookmarks."));
            }
            None => {
                bookmarks.push(path.clone());
                self.status = Some(format!("Bookmarked {path}."));
            }
        }
        self.save_vault_settings(cx);
        cx.notify();
    }

    pub(super) fn bookmark_active_note(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.active_note().map(|note| note.path.clone()) {
            self.toggle_bookmark(path, cx);
        }
    }

    /// Bookmarks follow a file or folder that moved.
    pub(super) fn bookmarks_moved(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let mut changed = false;
        for bookmark in &mut self.vault_settings.bookmarks {
            if inside(bookmark, from) {
                *bookmark = format!("{to}{}", &bookmark[from.len()..]);
                changed = true;
            }
        }
        if changed {
            self.save_vault_settings(cx);
        }
    }

    /// Bookmarks of a deleted file or folder go with it.
    pub(super) fn bookmarks_forget(&mut self, path: &str, cx: &mut Context<Self>) {
        let before = self.vault_settings.bookmarks.len();
        self.vault_settings.bookmarks.retain(|bookmark| !inside(bookmark, path));
        if self.vault_settings.bookmarks.len() != before {
            self.save_vault_settings(cx);
        }
    }

    pub(super) fn render_bookmarks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .vault_settings
            .bookmarks
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let is_note = self.cache.notes.contains_key(path);
                let name = path.rsplit('/').next().unwrap_or(path);
                let label = if is_note { name.trim_end_matches(".md").to_string() } else { format!("{name}/") };
                let (open, remove) = (path.clone(), path.clone());
                div()
                    .id(("bookmark", index))
                    .group("bookmark")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(div().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                    .child(div().text_size(px(11.)).text_color(color(theme::MUTED)).child(parent(path).to_string()))
                    .child(
                        div()
                            .id(("bookmark-remove", index))
                            .px(px(4.))
                            .text_color(color(theme::MUTED))
                            .hover(|style| style.text_color(color(theme::TEXT)))
                            .child("\u{2715}")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle_bookmark(remove.clone(), cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if this.cache.notes.contains_key(&open) {
                            let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::Current };
                            this.open(open.clone(), open_in, window, cx);
                        } else {
                            // A folder: show it in the file tree.
                            let mut dir = open.clone();
                            loop {
                                this.expanded.insert(dir.clone());
                                this.load_dir(dir.clone(), cx);
                                if dir.is_empty() {
                                    break;
                                }
                                dir = parent(&dir).to_string();
                            }
                            this.sidebar_mode = SidebarMode::Files;
                            cx.notify();
                        }
                    }))
            })
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .px(px(12.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child("No bookmarks. Use \"Bookmark this note\", or Bookmark in a file's menu.")
        });
        div().id("bookmarks").flex_1().overflow_y_scroll().children(empty).children(rows)
    }
}
