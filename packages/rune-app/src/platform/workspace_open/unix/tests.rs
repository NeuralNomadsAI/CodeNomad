use super::*;

fn entry(action: Target, folder: bool) -> Open {
    Open::Entry { action, folder }
}

fn assert_command(command: &Command, program: &str, args: &[&str], cwd: &Path) {
    assert_eq!(command.get_program(), OsStr::new(program));
    assert_eq!(command.get_args().collect::<Vec<_>>(), args);
    assert_eq!(command.get_current_dir(), Some(cwd));
}

fn echo(name: &OsStr) -> Option<PathBuf> {
    Some(PathBuf::from(name))
}

#[test]
fn closing_the_project_during_an_open_attempt_cancels_the_fallback() {
    let mut owner = Some(std::sync::Arc::new(()));
    let weak = std::sync::Arc::downgrade(owner.as_ref().unwrap());
    let mut launches = Vec::new();
    let commands = vec![Command::new("xdg-open"), Command::new("gio")];
    try_candidates(commands, &weak, |command| {
        launches.push(command.get_program().to_owned());
        drop(owner.take());
        Err(io::ErrorKind::NotFound.into())
    })
    .unwrap();
    assert_eq!(launches, ["xdg-open"]);
}

#[test]
fn snap_launchers_keep_the_validated_application_alias() {
    let parent = std::env::current_dir().unwrap();
    let root = parent.join("fixture-checkout");
    let code = parent.join("snap/bin/code");
    let snap = parent.join("usr/bin/snap");
    assert_eq!(
        checked_executable(&root, &code, |_| Ok(snap.clone()), |path| path == snap),
        Some(code.clone()),
    );
    assert!(checked_executable(&root, &code, |_| Ok(root.join("snap")), |_| true).is_none());
}

#[test]
fn default_launch_refuses_executables_and_application_bundles() {
    for desktop in [Desktop::Mac, Desktop::Linux] {
        assert!(may_open_default(desktop, Path::new("folder"), true, true));
        assert!(may_open_default(
            desktop,
            Path::new("README.txt"),
            false,
            false
        ));
        assert!(!may_open_default(
            desktop,
            Path::new("README.txt"),
            false,
            true
        ));
        for path in [
            "Build.Desktop",
            "launch.bat",
            "launch.cmd",
            "program.AppImage",
            "program.exe",
            "location.url",
            "session.Terminal",
            "local.fileloc",
            "remote.inetloc",
        ] {
            assert!(!may_open_default(desktop, Path::new(path), false, false));
        }
    }
    assert!(!may_open_default(
        Desktop::Mac,
        Path::new("Utility.APP"),
        true,
        true
    ));
    assert!(!may_open_default(
        Desktop::Mac,
        Path::new("Utility.Workflow"),
        true,
        true
    ));
    assert!(may_open_default(
        Desktop::Linux,
        Path::new("Utility.APP"),
        true,
        true
    ));
}

#[test]
fn executable_and_path_aliases_cannot_resolve_into_the_checkout() {
    let parent = std::env::current_dir().unwrap();
    let root = parent.join("fixture-checkout");
    let checkout_bin = root.join("bin");
    let trusted_bin = parent.join("fixture-bin");
    assert!(
        outside_checkout(
            &root,
            Path::new("relative-bin"),
            |_| Ok(trusted_bin.clone())
        )
        .is_none()
    );
    assert!(outside_checkout(&root, &checkout_bin, |_| Ok(trusted_bin.clone())).is_none());
    assert!(
        outside_checkout(&root, &parent.join("bin-alias"), |_| Ok(
            checkout_bin.clone()
        ))
        .is_none()
    );
    assert!(
        outside_checkout(&root, &trusted_bin.join("code"), |_| Ok(
            checkout_bin.join("code")
        ))
        .is_none()
    );
    assert_eq!(
        outside_checkout(&root, &parent.join("system-bin-alias"), |_| Ok(
            trusted_bin.clone()
        )),
        Some(trusted_bin),
    );
}

#[test]
fn mac_uses_launch_services_for_files_finder_terminals_and_editors() {
    let folder = "/work/checkout with spaces";
    let file = "/work/checkout with spaces/-$'document.txt";
    for (action, path, args) in [
        (
            entry(Target::Default, true),
            folder,
            vec!["-a", "Finder", folder],
        ),
        (entry(Target::Default, false), file, vec![file]),
        (entry(Target::Reveal, false), file, vec!["-R", file]),
        (
            Open::Editor(Editor::VsCode),
            folder,
            vec!["-a", "Visual Studio Code", folder],
        ),
        (
            Open::Editor(Editor::Cursor),
            folder,
            vec!["-a", "Cursor", folder],
        ),
        (Open::Editor(Editor::Zed), folder, vec!["-a", "Zed", folder]),
        (
            Open::Editor(Editor::VsCodium),
            folder,
            vec!["-a", "VSCodium", folder],
        ),
    ] {
        let commands = commands(Desktop::Mac, Path::new(path), action, None, echo).unwrap();
        assert_eq!(commands.len(), 1);
        assert_command(&commands[0], "/usr/bin/open", &args, Path::new(folder));
    }
    let commands = commands(
        Desktop::Mac,
        Path::new(folder),
        entry(Target::Terminal, true),
        None,
        echo,
    )
    .unwrap();
    assert_eq!(commands.len(), 2);
    assert_command(
        &commands[0],
        "/usr/bin/open",
        &["-a", "Terminal", folder],
        Path::new(folder),
    );
    assert_command(
        &commands[1],
        "/usr/bin/open",
        &["-a", "iTerm", folder],
        Path::new(folder),
    );
}

#[test]
fn linux_opens_literal_paths_and_reveals_the_parent_with_a_gio_fallback() {
    let folder = "/work/checkout";
    let file = "/work/checkout/-$'document.txt";
    for (action, folder_entry, path, argument) in [
        (Target::Default, true, folder, folder),
        (Target::Default, false, file, file),
        (Target::Reveal, false, file, folder),
    ] {
        let commands = commands(
            Desktop::Linux,
            Path::new(path),
            entry(action, folder_entry),
            None,
            echo,
        )
        .unwrap();
        assert_eq!(commands.len(), 2);
        assert_command(&commands[0], "xdg-open", &[argument], Path::new(folder));
        assert_command(&commands[1], "gio", &["open", argument], Path::new(folder));
    }
}

#[test]
fn linux_selects_installed_terminals_and_editors_and_never_treats_files_as_cwd() {
    let folder = Path::new("/work/checkout");
    let terminal = OsStr::new("/opt/My Terminal");
    let terminals = commands(
        Desktop::Linux,
        folder,
        entry(Target::Terminal, true),
        Some(terminal),
        |name| ([terminal, OsStr::new("konsole")].contains(&name)).then(|| PathBuf::from(name)),
    )
    .unwrap();
    assert_eq!(terminals.len(), 2);
    assert_command(&terminals[0], "/opt/My Terminal", &[], folder);
    assert_command(&terminals[1], "konsole", &[], folder);
    for (editor, programs) in [
        (Editor::VsCode, &["code"][..]),
        (Editor::Cursor, &["cursor"][..]),
        (Editor::Zed, &["zeditor", "zed"][..]),
        (Editor::VsCodium, &["codium"][..]),
    ] {
        let found = commands(Desktop::Linux, folder, Open::Editor(editor), None, echo).unwrap();
        assert_eq!(found.len(), programs.len());
        for (command, program) in found.iter().zip(programs) {
            assert_command(command, program, &["/work/checkout"], folder);
        }
        assert!(
            commands(Desktop::Linux, folder, Open::Editor(editor), None, |_| None)
                .unwrap()
                .is_empty()
        );
    }
    for os in [Desktop::Mac, Desktop::Linux] {
        assert_eq!(
            commands(
                os,
                &folder.join("file"),
                entry(Target::Terminal, false),
                None,
                echo
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::NotADirectory,
        );
    }
}
