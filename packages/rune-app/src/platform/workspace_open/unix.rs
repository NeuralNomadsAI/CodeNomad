#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::WorkspaceTarget;
use super::{Editor, Target};
use crate::platform::Desktop;
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::Weak,
};

enum Open {
    Entry { action: Target, folder: bool },
    Editor(Editor),
}

fn may_open_default(desktop: Desktop, path: &Path, folder: bool, executable: bool) -> bool {
    if folder {
        return desktop != Desktop::Mac || !super::is_application_bundle(path);
    }
    if executable {
        return false;
    }
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    if extension.len() > 11 {
        return true;
    }
    let mut buf = [0u8; 11];
    for (dst, src) in buf.iter_mut().zip(extension.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    !matches!(
        &buf[..extension.len()],
        b"appimage"
            | b"application"
            | b"bat"
            | b"chm"
            | b"cmd"
            | b"com"
            | b"command"
            | b"cpl"
            | b"desktop"
            | b"exe"
            | b"fileloc"
            | b"inetloc"
            | b"jar"
            | b"lnk"
            | b"msi"
            | b"msp"
            | b"pif"
            | b"scr"
            | b"terminal"
            | b"url"
            | b"webloc"
    )
}

fn commands(
    desktop: Desktop,
    selected: &Path,
    action: Open,
    terminal: Option<&OsStr>,
    mut executable: impl FnMut(&OsStr) -> Option<PathBuf>,
) -> io::Result<Vec<Command>> {
    let cwd = match action {
        Open::Entry {
            action: Target::Terminal,
            folder: false,
        } => {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Open::Entry { folder: false, .. } => {
            selected.parent().ok_or(io::ErrorKind::InvalidInput)?
        }
        _ => selected,
    };
    let mut candidates = Vec::new();
    let mut add = |program: &OsStr, args: &[&str], path: Option<&Path>| {
        if let Some(program) = executable(program) {
            let mut command = Command::new(program);
            command.args(args).args(path).current_dir(cwd);
            candidates.push(command);
        }
    };
    match (desktop, action) {
        (Desktop::Mac, action) => {
            let open = OsStr::new("/usr/bin/open");
            let args: &[&str] = match action {
                Open::Entry {
                    action: Target::Terminal,
                    ..
                } => {
                    add(open, &["-a", "Terminal"], Some(selected));
                    &["-a", "iTerm"]
                }
                Open::Entry {
                    action: Target::Reveal,
                    ..
                } => &["-R"],
                Open::Entry {
                    action: Target::Default,
                    folder: true,
                } => &["-a", "Finder"],
                Open::Entry {
                    action: Target::Default,
                    folder: false,
                } => &[],
                Open::Editor(editor) => &[
                    "-a",
                    match editor {
                        Editor::VsCode => "Visual Studio Code",
                        Editor::Cursor => "Cursor",
                        Editor::Zed => "Zed",
                        Editor::VsCodium => "VSCodium",
                    },
                ],
            };
            add(open, args, Some(selected));
        }
        (
            Desktop::Linux,
            Open::Entry {
                action: Target::Terminal,
                ..
            },
        ) => {
            for name in terminal.into_iter().chain(
                [
                    "xdg-terminal-exec",
                    "x-terminal-emulator",
                    "gnome-terminal",
                    "konsole",
                    "kitty",
                    "alacritty",
                    "wezterm",
                    "xterm",
                ]
                .map(OsStr::new),
            ) {
                add(name, &[], None);
            }
        }
        (Desktop::Linux, Open::Entry { .. }) => {
            add(OsStr::new("xdg-open"), &[], Some(selected));
            add(OsStr::new("gio"), &["open"], Some(selected));
        }
        (Desktop::Linux, Open::Editor(editor)) => {
            let names: &[&str] = match editor {
                Editor::VsCode => &["code"],
                Editor::Cursor => &["cursor"],
                Editor::Zed => &["zeditor", "zed"],
                Editor::VsCodium => &["codium"],
            };
            for name in names {
                add(OsStr::new(name), &[], Some(selected));
            }
        }
        (Desktop::Windows, _) => return Err(io::ErrorKind::Unsupported.into()),
    }
    Ok(candidates)
}

fn outside_checkout(
    root: &Path,
    path: &Path,
    canonicalize: impl FnOnce(&Path) -> io::Result<PathBuf>,
) -> Option<PathBuf> {
    if !path.is_absolute() || path.starts_with(root) {
        return None;
    }
    let physical = canonicalize(path).ok()?;
    (!physical.starts_with(root)).then_some(physical)
}

fn checked_executable(
    root: &Path,
    invocation: &Path,
    canonicalize: impl FnOnce(&Path) -> io::Result<PathBuf>,
    executable: impl FnOnce(&Path) -> bool,
) -> Option<PathBuf> {
    let physical = outside_checkout(root, invocation, canonicalize)?;
    // Snap and other multicall launchers select the application from the invocation name.
    executable(&physical).then(|| invocation.to_owned())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn launch(
    root: &Path,
    selected: &Path,
    action: Target,
    owner: &Weak<()>,
) -> io::Result<()> {
    launch_entry(Some(root), selected, action, owner)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn launch_local(selected: &Path, owner: &Weak<()>) -> io::Result<()> {
    launch_entry(None, selected, Target::Default, owner)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launch_entry(
    root: Option<&Path>,
    selected: &Path,
    action: Target,
    owner: &Weak<()>,
) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = selected.metadata()?;
    if cfg!(target_os = "linux") && action == Target::Reveal {
        return rune::reveal_path(selected).map_err(io::Error::other);
    }
    let folder = metadata.is_dir();
    if action == Target::Default && !(folder || metadata.is_file()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if action == Target::Default
        && !may_open_default(
            Desktop::CURRENT.ok_or(io::ErrorKind::Unsupported)?,
            selected,
            folder,
            metadata.permissions().mode() & 0o111 != 0,
        )
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    launch_first(root, selected, Open::Entry { action, folder }, owner)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn launch_workspace(
    folder: &Path,
    target: WorkspaceTarget,
    owner: &Weak<()>,
) -> io::Result<()> {
    match target {
        WorkspaceTarget::Folder => launch(folder, folder, Target::Default, owner),
        WorkspaceTarget::Terminal => launch(folder, folder, Target::Terminal, owner),
        WorkspaceTarget::Editor(editor) => {
            launch_first(Some(folder), folder, Open::Editor(editor), owner)
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launch_first(
    root: Option<&Path>,
    selected: &Path,
    action: Open,
    owner: &Weak<()>,
) -> io::Result<()> {
    use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};

    let desktop = Desktop::CURRENT.ok_or(io::ErrorKind::Unsupported)?;
    let terminal = std::env::var_os("TERMINAL");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let outside = |path: &Path| match root {
        Some(root) => outside_checkout(root, path, |path| path.canonicalize()),
        None => path
            .is_absolute()
            .then(|| path.canonicalize().ok())
            .flatten(),
    };
    let system: Vec<_> = ["/usr/bin", "/bin"]
        .into_iter()
        .filter_map(|dir| outside(Path::new(dir)).filter(|dir| dir.is_dir()))
        .collect();
    if system.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let search: Vec<_> = std::env::split_paths(&path)
        .filter_map(|dir| outside(&dir).filter(|dir| dir.is_dir()))
        .chain(system.iter().cloned())
        .collect();
    let system_opener = matches!(
        action,
        Open::Entry {
            action: Target::Default | Target::Reveal,
            ..
        }
    );
    // Generic file handlers may invoke other tools. Only an explicitly chosen terminal or
    // editor gets the user's filtered search path for its own environment.
    let search = if system_opener { &system } else { &search };
    let child_path = std::env::join_paths(search).map_err(io::Error::other)?;
    let executable = |name: &OsStr| {
        let name = Path::new(name);
        let is_exec = |path: &Path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        };
        let installed = |path: &Path| match root {
            Some(root) => checked_executable(root, path, |path| path.canonicalize(), is_exec),
            None => outside(path)
                .filter(|physical| is_exec(physical))
                .map(|_| path.to_owned()),
        };
        if name.is_absolute() {
            return installed(name);
        }
        if name.file_name() != Some(name.as_os_str()) {
            return None;
        }
        search
            .iter()
            .map(|dir| dir.join(name))
            .find_map(|path| installed(&path))
    };
    let candidates = commands(desktop, selected, action, terminal.as_deref(), executable)?;
    try_candidates(candidates, owner, |command| {
        let mut child = command
            .env("PATH", &child_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if desktop == Desktop::Mac {
            return exit_result(child.wait()?);
        }
        // Linux launchers can hand off immediately or stay alive as the application.
        for _ in 0..10 {
            if let Some(status) = child.try_wait()? {
                return exit_result(status);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if let Some(status) = child.try_wait()? {
            return exit_result(status);
        }
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    })
}

fn try_candidates(
    candidates: Vec<Command>,
    owner: &Weak<()>,
    mut start: impl FnMut(&mut Command) -> io::Result<()>,
) -> io::Result<()> {
    let mut error = io::ErrorKind::NotFound.into();
    for mut command in candidates {
        if owner.strong_count() == 0 {
            return Ok(());
        }
        match start(&mut command) {
            Ok(()) => return Ok(()),
            Err(next) => error = next,
        }
    }
    Err(error)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exit_result(status: std::process::ExitStatus) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(status.to_string()))
    }
}

#[cfg(test)]
mod tests;
