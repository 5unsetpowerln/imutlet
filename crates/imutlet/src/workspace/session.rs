//! The workspace's layout kept in the vault: which notes are open in which tabs and
//! panes, restored when the vault opens again.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use gpui::{Context, Window};
use serde::{Deserialize, Serialize};

use super::Workspace;
use super::tabs::Pane;

pub(super) const LAYOUT_PATH: &str = ".imutlet/workspace.json";
/// How long the layout must stay the same before it is written.
const SAVE_DELAY: Duration = Duration::from_millis(800);

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SavedPane {
    /// The note of each tab, or none for an empty tab.
    pub tabs: Vec<Option<String>>,
    pub active: usize,
}

/// Where a note was when it was last closed: its selection and how far it was
/// scrolled, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SavedPosition {
    pub anchor: usize,
    pub head: usize,
    pub scroll: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SavedLayout {
    pub panes: Vec<SavedPane>,
    pub pane: usize,
    /// How the panes are arranged; side by side when missing.
    pub tree: Option<super::split::Node>,
    /// The widths of the left and right sidebars, in pixels.
    pub sidebar_width: Option<u32>,
    pub panel_width: Option<u32>,
    /// Where each note was when its tab last left it.
    pub positions: std::collections::BTreeMap<String, SavedPosition>,
}

impl Workspace {
    fn current_layout(&self) -> SavedLayout {
        SavedLayout {
            panes: self
                .panes
                .iter()
                .map(|pane| SavedPane {
                    // A tab still reading its note counts as showing it.
                    tabs: pane.tabs.iter().map(|tab| tab.path().map(str::to_string).or_else(|| tab.opening.clone())).collect(),
                    active: pane.active,
                })
                .collect(),
            pane: self.pane,
            tree: Some(self.pane_tree.clone()),
            sidebar_width: Some(self.sidebar_width.round() as u32),
            panel_width: Some(self.panel_width.round() as u32),
            positions: self.positions.clone(),
        }
    }

    /// Keeps where tab `id` is in its note, for when the note opens again.
    pub(super) fn remember_position(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some((path, editor)) = self.tab(id).and_then(|tab| Some((tab.note.as_ref()?.path.clone(), tab.editor.clone()))) else {
            return;
        };
        let (anchor, head, scroll) = editor.read(cx).position();
        self.positions.insert(path, SavedPosition { anchor, head, scroll: scroll.round() as u32 });
    }

    /// Positions follow a file or folder that moved.
    pub(super) fn positions_moved(&mut self, from: &str, to: &str) {
        let moved: Vec<String> = self.positions.keys().filter(|path| super::files::inside(path, from)).cloned().collect();
        for path in moved {
            if let Some(position) = self.positions.remove(&path) {
                self.positions.insert(format!("{to}{}", &path[from.len()..]), position);
            }
        }
    }

    /// Writes the layout when it changed and then stayed the same for a moment.
    /// Called on every render, which follows every change.
    pub(super) fn watch_layout(&mut self, cx: &mut Context<Self>) {
        if self.fs.is_none() || self.restore.is_some() {
            return;
        }
        let layout = self.current_layout();
        let mut hasher = DefaultHasher::new();
        layout.hash(&mut hasher);
        let signature = hasher.finish();
        if self.layout_signature == Some(signature) {
            return;
        }
        let first = self.layout_signature.is_none();
        self.layout_signature = Some(signature);
        if first {
            // What the window starts with is not worth writing.
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(&layout) else {
            return;
        };
        self.layout_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, cx| {
                let job = move |fs: &dyn imutlet_remote::Fs| {
                    if fs.stat(".imutlet")?.is_none() {
                        fs.create_dir(".imutlet")?;
                    }
                    fs.write(LAYOUT_PATH, &bytes, None).map(drop)
                };
                this.run(cx, job, |_, _, _| {}).detach();
            })
            .ok();
        }));
    }

    /// Reads the layout kept in the vault, to restore it at the next render: all of
    /// it, or without its tabs and panes when `tabs` is false.
    pub(super) fn load_layout(&mut self, tabs: bool, cx: &mut Context<Self>) {
        self.run(cx, |fs| fs.read(LAYOUT_PATH), move |this, result, cx| {
            let mut layout = result.ok().and_then(|file| serde_json::from_slice::<SavedLayout>(&file.bytes).ok()).unwrap_or_default();
            if !tabs {
                layout.panes.clear();
            }
            this.restore = Some(layout);
            cx.notify();
        })
        .detach();
    }

    /// Opens the panes and tabs of a kept layout, if it has any.
    pub(super) fn restore_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.restore.take() else {
            return;
        };
        self.positions = layout.positions;
        if let Some(width) = layout.sidebar_width {
            self.sidebar_width = width as f32;
        }
        if let Some(width) = layout.panel_width {
            self.panel_width = width as f32;
        }
        let wanted: Vec<SavedPane> = layout.panes.into_iter().filter(|pane| !pane.tabs.is_empty()).collect();
        if wanted.is_empty() {
            return;
        }
        let mut panes = Vec::new();
        let mut loads = Vec::new();
        for saved in wanted {
            let mut pane = Pane { tabs: Vec::new(), active: saved.active.min(saved.tabs.len() - 1) };
            for path in saved.tabs {
                let tab = self.make_tab(window, cx);
                // A note deleted since is left out, its tab kept empty.
                if let Some(path) = path.filter(|path| self.index.values().flatten().any(|known| known == path)) {
                    loads.push((tab.id, path));
                }
                pane.tabs.push(tab);
            }
            panes.push(pane);
        }
        self.pane = layout.pane.min(panes.len() - 1);
        self.pane_tree = layout.tree.filter(|tree| tree.fits(panes.len())).unwrap_or_else(|| super::split::Node::row(panes.len()));
        self.panes = panes;
        for (id, path) in loads {
            self.load(id, path, false, cx);
        }
        self.refocus = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_layout_reads_back_and_tolerates_missing_fields() {
        let layout = SavedLayout {
            panes: vec![SavedPane { tabs: vec![Some("a.md".into()), None], active: 1 }, SavedPane { tabs: vec![Some("b.md".into())], active: 0 }],
            pane: 1,
            tree: Some(super::super::split::Node::row(2)),
            sidebar_width: Some(300),
            panel_width: None,
            positions: [("a.md".to_string(), SavedPosition { anchor: 4, head: 9, scroll: 120 })].into(),
        };
        let bytes = serde_json::to_vec(&layout).unwrap();
        assert_eq!(serde_json::from_slice::<SavedLayout>(&bytes).unwrap(), layout);
        let partial: SavedLayout = serde_json::from_str(r#"{"panes": [{"tabs": ["a.md"]}]}"#).unwrap();
        assert_eq!(partial.panes[0].active, 0);
        assert_eq!(partial.pane, 0);
        assert!(partial.positions.is_empty());
    }
}
