mod editor;
mod theme;
mod workspace;

use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Bounds, KeyBinding, WindowBounds, WindowOptions, actions, prelude::*, px, size};
use imutlet_remote::{SshOptions, SshTarget};

use editor::primary;
use workspace::{Location, Workspace};

actions!(app, [Quit]);

const USAGE: &str = "usage: imutlet [--ssh-arg ARG]... [FOLDER | NOTE.md | ssh://[USER@]HOST[:PORT]/FOLDER]

Opens a folder of notes (the current folder by default), or the folder of a note
with that note open. An ssh:// URL opens a folder on another machine without
copying its files here. Each --ssh-arg is passed on to ssh, such as -i KEY.";

/// Where to open, and the note to open first.
fn parse_args() -> Result<(Location, Option<String>), String> {
    let mut ssh_args = Vec::new();
    let mut target = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--ssh-arg=") {
            ssh_args.push(value.to_string());
        } else if arg == "--ssh-arg" {
            ssh_args.push(args.next().ok_or("--ssh-arg needs a value")?);
        } else if arg == "-h" || arg == "--help" {
            return Err(String::new());
        } else if target.is_none() {
            target = Some(arg);
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    let target = target.unwrap_or_else(|| ".".to_string());
    if target.starts_with("ssh://") {
        let parsed = SshTarget::parse(&target).ok_or_else(|| format!("not an ssh URL: {target}"))?;
        let options = SshOptions { extra_args: ssh_args, ..Default::default() };
        return Ok((Location::Ssh(parsed, options), None));
    }
    let path = PathBuf::from(&target);
    if path.is_file() {
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
        Ok((Location::Local(dir.to_path_buf()), name))
    } else {
        Ok((Location::Local(path), None))
    }
}

fn main() {
    let (location, initial) = match parse_args() {
        Ok(parsed) => parsed,
        Err(error) => {
            if !error.is_empty() {
                eprintln!("imutlet: {error}");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
        editor::bind_keys(cx);
        workspace::bind_keys(cx);
        cx.bind_keys([KeyBinding::new(primary!("q"), Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            move |window, cx| cx.new(|cx| Workspace::new(location, initial, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
