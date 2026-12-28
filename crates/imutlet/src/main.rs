mod askpass;
mod editor;
mod fork;
mod render;
mod settings;
mod theme;
mod ui;
mod workspace;

use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Bounds, KeyBinding, WindowBounds, WindowOptions, actions, prelude::*, px, size};
use imutlet_remote::{SshOptions, SshTarget};

use editor::primary;
use workspace::{Location, Workspace};

actions!(app, [Quit]);

const USAGE: &str = "usage: imutlet [--fork] [--ssh-arg ARG]... [FOLDER | NOTE.md | ssh://[USER@]HOST[:PORT]/FOLDER]

Opens a folder of notes (the current folder by default), or the folder of a note
with that note open. An ssh:// URL opens a folder on another machine without
copying its files here. Each --ssh-arg is passed on to ssh, such as -i KEY.
--fork starts the app apart from the terminal and returns at once.";

/// What the command line asks for.
struct Args {
    /// Where to open, and the note to open first.
    location: Location,
    initial: Option<String>,
    /// The arguments without `--fork`, when it was given: the app runs again with
    /// them, apart from the terminal.
    fork: Option<Vec<String>>,
}

fn parse_args() -> Result<Args, String> {
    let mut ssh_args = Vec::new();
    let mut target = None;
    let mut fork = false;
    let mut forwarded = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--fork" {
            fork = true;
            continue;
        }
        forwarded.push(arg.clone());
        if let Some(value) = arg.strip_prefix("--ssh-arg=") {
            ssh_args.push(value.to_string());
        } else if arg == "--ssh-arg" {
            let value = args.next().ok_or("--ssh-arg needs a value")?;
            forwarded.push(value.clone());
            ssh_args.push(value);
        } else if arg == "-h" || arg == "--help" {
            return Err(String::new());
        } else if target.is_none() {
            target = Some(arg);
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    let fork = fork.then_some(forwarded);
    let target = target.unwrap_or_else(|| ".".to_string());
    let (location, initial) = parse_target(&target, ssh_args)?;
    Ok(Args { location, initial, fork })
}

/// Where a typed location points: a folder, a note in a folder (to open first), or
/// an ssh:// URL of a folder on another machine.
pub fn parse_target(target: &str, ssh_args: Vec<String>) -> Result<(Location, Option<String>), String> {
    if target.starts_with("ssh://") {
        let parsed = SshTarget::parse(target).ok_or_else(|| format!("not an ssh URL: {target}"))?;
        let options = SshOptions { extra_args: ssh_args, ..Default::default() };
        return Ok((Location::Ssh(parsed, options), None));
    }
    let path = PathBuf::from(target);
    if path.is_file() {
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
        Ok((Location::Local(dir.to_path_buf()), name))
    } else if path.is_dir() || target == "." {
        Ok((Location::Local(path), None))
    } else {
        Err(format!("{target} is not a folder"))
    }
}

/// Opens a window on a vault.
pub fn open_vault(location: Location, initial: Option<String>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
    cx.open_window(
        WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
        move |window, cx| cx.new(|cx| Workspace::new(location, initial, window, cx)),
    )
    .detach_and_log_err(cx);
}

/// Binds every key: the defaults, then the hotkeys set in the settings over them.
/// Called again whenever those hotkeys change.
pub fn bind_all_keys(cx: &mut App) {
    cx.clear_key_bindings();
    editor::bind_keys(cx);
    ui::text_input::bind_keys(cx);
    workspace::bind_keys(cx);
    cx.bind_keys([KeyBinding::new(primary!("q"), Quit, None)]);
    workspace::apply_hotkeys(&settings::AppSettings::load().hotkeys, cx);
}

fn main() {
    // Run by ssh to ask the user something: no window of its own.
    if let Some(code) = askpass::run_if_asked() {
        std::process::exit(code);
    }
    // Run by another imutlet over ssh to serve a vault of this machine on stdin and
    // stdout: no window either.
    let mut words = std::env::args().skip(1);
    if words.next().as_deref() == Some("--server") {
        let code = match (words.next(), words.next()) {
            (Some(root), None) => match imutlet_remote::serve_root(&root) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("imutlet: {error}");
                    1
                }
            },
            _ => {
                eprintln!("usage: imutlet --server PATH");
                2
            }
        };
        std::process::exit(code);
    }
    let args = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            if !error.is_empty() {
                eprintln!("imutlet: {error}");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Some(forwarded) = &args.fork {
        if let Err(error) = fork::spawn_detached(forwarded) {
            eprintln!("imutlet: could not start apart from the terminal: {error}");
            std::process::exit(1);
        }
        return;
    }
    let Args { location, initial, .. } = args;
    // A missing theme leaves the default one shown; the settings page tells of it.
    settings::AppSettings::load().apply().ok();
    gpui_platform::application().run(move |cx: &mut App| {
        bind_all_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        open_vault(location, initial, cx);
        cx.activate(true);
    });
}
