//! Opening a vault on another machine from the palette: pick or type an ssh host,
//! answer what ssh asks, then pick a folder there to open in a new window.

use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use gpui::{Context, Window};
use imutlet_remote::{Fs, SshOptions, SshTarget, connect_ssh};

use super::files::Overlay;
use super::picker::{PickerItem, PickerTarget};
use super::{Workspace, join, parent};

/// A host to connect to, with the ssh options it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemoteHost {
    /// `[user@]host[:port]`, or a name from the ssh configuration.
    pub destination: String,
    pub ssh_args: Vec<String>,
}

/// A connection made to pick a folder, kept while the folders are shown.
pub(super) struct RemoteBrowse {
    fs: Arc<dyn Fs>,
    target: SshTarget,
    ssh_args: Vec<String>,
    _askpass: Option<crate::askpass::Session>,
}

/// What a folder item does: open the folder shown, or show another.
pub(super) enum FolderChoice {
    Open,
    Show(String),
}

/// The `Host` names of an ssh configuration, leaving out patterns.
pub(super) fn config_hosts(config: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        let (keyword, rest) = line.split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or((line, ""));
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for name in rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=').split_whitespace() {
            if !name.contains(['*', '?', '!']) && !hosts.iter().any(|host| host == name) {
                hosts.push(name.to_string());
            }
        }
    }
    hosts
}

/// Reads what was typed as a host: `[user@]host[:port]`, or an ssh command line whose
/// options are kept (`ssh -p 2222 -i key user@host`).
pub(super) fn parse_host(typed: &str) -> Option<RemoteHost> {
    let mut words = typed.split_whitespace().peekable();
    if words.peek() == Some(&"ssh") {
        words.next();
    }
    let mut ssh_args = Vec::new();
    let mut destination = None;
    while let Some(word) = words.next() {
        if destination.is_some() {
            // A remote command has no place here.
            return None;
        }
        if let Some(flags) = word.strip_prefix('-') {
            ssh_args.push(word.to_string());
            // These options take a value; the value may follow in the same word.
            if flags.len() == 1 && "BbcDEeFIiJLlmOoPpQRSWw".contains(flags) {
                ssh_args.push(words.next()?.to_string());
            }
        } else {
            destination = Some(word.to_string());
        }
    }
    let destination = destination?;
    SshTarget::parse(&format!("ssh://{destination}"))?;
    Some(RemoteHost { destination, ssh_args })
}

/// The URL of a folder on a host: home-relative, as `notes` or `~/notes`, or absolute.
fn folder_url(target: &SshTarget, folder: &str) -> String {
    let user = target.user.as_ref().map(|user| format!("{user}@")).unwrap_or_default();
    let port = target.port.map(|port| format!(":{port}")).unwrap_or_default();
    let path = if folder.starts_with('/') {
        folder.to_string()
    } else {
        let relative = folder.trim_start_matches('~').trim_start_matches('/');
        if relative.is_empty() { "/~".to_string() } else { format!("/~/{relative}") }
    };
    format!("ssh://{user}{}{port}{path}", target.host)
}

impl Workspace {
    /// Lists the hosts opened lately and those of `~/.ssh/config`, to connect to one or
    /// to one typed.
    pub(super) fn open_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut hosts: Vec<(RemoteHost, &str)> = Vec::new();
        for vault in crate::settings::AppSettings::load().recent_vaults {
            if let Some(target) = SshTarget::parse(&vault.target) {
                let host = RemoteHost { destination: target.label(), ssh_args: vault.ssh_args };
                if !hosts.iter().any(|(known, _)| *known == host) {
                    hosts.push((host, "opened lately"));
                }
            }
        }
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let config = home.and_then(|home| std::fs::read_to_string(std::path::Path::new(&home).join(".ssh").join("config")).ok());
        for name in config_hosts(&config.unwrap_or_default()) {
            let host = RemoteHost { destination: name, ssh_args: Vec::new() };
            if !hosts.iter().any(|(known, _)| *known == host) {
                hosts.push((host, "~/.ssh/config"));
            }
        }
        let items = hosts
            .iter()
            .map(|(host, from)| PickerItem { label: host.destination.clone(), detail: host.ssh_args.join(" "), hint: from.to_string() })
            .collect();
        let hosts = hosts.into_iter().map(|(host, _)| host).collect();
        self.open_picker("Connect to: pick a host, or type user@host:port or an ssh command...", items, PickerTarget::Hosts(hosts), window, cx);
    }

    /// Connects to a host to show its folders; what ssh asks is asked in this window.
    pub(super) fn connect_remote(&mut self, host: RemoteHost, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut target) = SshTarget::parse(&format!("ssh://{}", host.destination)) else {
            self.status = Some(format!("Not a host: {}", host.destination));
            return;
        };
        target.path = "~".to_string();
        let mut options = SshOptions { extra_args: host.ssh_args.clone(), ..Default::default() };
        let askpass = crate::askpass::session().map(|(session, mut questions)| {
            options.askpass = session.askpass();
            cx.spawn_in(window, async move |this, cx| {
                while let Some(question) = questions.next().await {
                    if this.update_in(cx, |this, window, cx| this.ask(question, window, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            session
        });
        self.status = Some(format!("Connecting to {}...", target.label()));
        cx.notify();
        let connecting = target.clone();
        let connect = cx.background_executor().spawn(async move { connect_ssh(&connecting, &options) });
        cx.spawn_in(window, async move |this, cx| {
            let result = connect.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(fs) => {
                    this.status = None;
                    let browse = Rc::new(RemoteBrowse { fs: Arc::new(fs), target, ssh_args: host.ssh_args, _askpass: askpass });
                    this.show_remote_folder(browse, String::new(), window, cx);
                }
                Err(error) => {
                    this.status = Some(format!("Could not connect to {}: {error}", target.label()));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Lists the folders in a folder of the remote home (`""` for the home itself).
    fn show_remote_folder(&mut self, browse: Rc<RemoteBrowse>, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let fs = browse.fs.clone();
        let listed = folder.clone();
        let list = cx.background_executor().spawn(async move { fs.list(&listed) });
        cx.spawn_in(window, async move |this, cx| {
            let result = list.await;
            this.update_in(cx, |this, window, cx| {
                let mut names: Vec<String> = match result {
                    Ok(entries) => entries.into_iter().filter(|entry| entry.is_dir && !entry.name.starts_with('.')).map(|entry| entry.name).collect(),
                    Err(error) => {
                        this.status = Some(format!("Could not list ~/{folder}: {error}"));
                        cx.notify();
                        return;
                    }
                };
                names.sort_by_key(|name| name.to_lowercase());
                let shown = if folder.is_empty() { "~".to_string() } else { format!("~/{folder}") };
                let host = browse.target.label();
                let mut items = vec![PickerItem { label: format!("Open {shown} as the vault"), detail: String::new(), hint: host.clone() }];
                let mut choices = vec![FolderChoice::Open];
                if !folder.is_empty() {
                    items.push(PickerItem { label: "..".into(), detail: String::new(), hint: String::new() });
                    choices.push(FolderChoice::Show(parent(&folder).to_string()));
                }
                for name in names {
                    items.push(PickerItem { label: format!("{name}/"), detail: shown.clone(), hint: String::new() });
                    choices.push(FolderChoice::Show(join(&folder, &name)));
                }
                let target = PickerTarget::RemoteFolders { browse, folder, choices };
                this.open_picker("Pick a folder, or type a path (~/notes, /srv/notes) and Shift+Enter...", items, target, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Acts on a folder item, or on a typed path with `typed`.
    pub(super) fn choose_remote_folder(
        &mut self,
        browse: Rc<RemoteBrowse>,
        folder: String,
        choice: Option<&FolderChoice>,
        typed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = match (typed, choice) {
            (Some(path), _) => path,
            (None, Some(FolderChoice::Open)) => folder,
            (None, Some(FolderChoice::Show(next))) => return self.show_remote_folder(browse, next.clone(), window, cx),
            (None, None) => return,
        };
        let url = folder_url(&browse.target, &open);
        match crate::parse_target(&url, browse.ssh_args.clone()) {
            Ok((location, initial)) => crate::open_vault(location, initial, cx),
            Err(error) => self.status = Some(error),
        }
        if matches!(self.overlay, Some(Overlay::Picker(_))) {
            self.overlay = None;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hosts_and_typed_destinations() {
        let config = "Host work notes\n  HostName 10.0.0.2\nHost *.lan !bad\nhost=pi\nMatch all\n";
        assert_eq!(config_hosts(config), vec!["work", "notes", "pi"]);
        assert_eq!(parse_host("me@box:2200"), Some(RemoteHost { destination: "me@box:2200".into(), ssh_args: vec![] }));
        assert_eq!(
            parse_host("ssh -p 2222 -i ~/.ssh/key -oIdentitiesOnly=yes me@box"),
            Some(RemoteHost {
                destination: "me@box".into(),
                ssh_args: vec!["-p".into(), "2222".into(), "-i".into(), "~/.ssh/key".into(), "-oIdentitiesOnly=yes".into()]
            })
        );
        assert_eq!(parse_host("ssh box ls"), None);
        assert_eq!(parse_host("ssh -p"), None);
        let target = SshTarget::parse("ssh://me@box:2200").unwrap();
        assert_eq!(folder_url(&target, ""), "ssh://me@box:2200/~");
        assert_eq!(folder_url(&target, "notes/work"), "ssh://me@box:2200/~/notes/work");
        assert_eq!(folder_url(&target, "~/notes"), "ssh://me@box:2200/~/notes");
        assert_eq!(folder_url(&target, "/srv/notes"), "ssh://me@box:2200/srv/notes");
    }
}
