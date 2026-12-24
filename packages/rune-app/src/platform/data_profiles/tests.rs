#[cfg(not(mobile))]
use super::relaunch::resolve_relaunch_executable;
use super::{
    DeleteOutcome, ProfileStatus, Roots, desktop_roots_with, format_size,
    inspect::{dir_in_use, measure_default_profile, scope_key_from_dir_name},
    manage::{delete_in_roots, delete_scope, list_in_roots},
    normalize_profile_input,
    relaunch::relaunch_command,
    selection::Selection,
};
use codenomad_desktop_webview::{DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[test]
fn normalizes_names_and_extracts_scope_keys() {
    assert_eq!(
        normalize_profile_input("default").as_deref(),
        Some("default")
    );
    assert_eq!(
        normalize_profile_input("STABLE").as_deref(),
        Some("default")
    );
    assert_eq!(normalize_profile_input("dev").as_deref(), Some("dev"));
    assert_eq!(normalize_profile_input("  "), None);
    assert_eq!(normalize_profile_input("../evil"), None);
    assert_eq!(scope_key_from_dir_name("dev-0123456789abcdef"), "dev");
    assert_eq!(scope_key_from_dir_name("stable-fedcba9876543210"), "stable");
}

#[test]
fn lists_and_deletes_only_non_current_available_scopes() {
    let root = std::env::temp_dir().join(format!(
        "rune-data-profiles-{}",
        codenomad_client::http::client_id().unwrap()
    ));
    let roots = Roots {
        electron_base: root.join("electron"),
        webview_root: root.join("webview"),
        tauri_data_parent: root.join("tauri-data"),
    };
    let selection = Selection::new(
        None,
        &root,
        &root,
        roots.electron_base.clone(),
        &roots.tauri_data_parent,
    );
    let scope = selection.scope_dir("dev").unwrap();
    let current = Some(scope.as_str());
    let dev_dir = roots.electron_base.join("scopes").join(&scope);
    let qa_dir = roots.electron_base.join("scopes/qa-1122334455667788");
    let rune_root = roots.rune_state_root();
    let qa_state = rune_root.join("qa-1122334455667788");
    let remote_state = rune_root.join("remote-1234567890abcdef");
    fs::create_dir_all(&dev_dir).unwrap();
    fs::create_dir_all(&qa_dir).unwrap();
    fs::create_dir_all(&qa_state).unwrap();
    fs::create_dir_all(&remote_state).unwrap();
    fs::write(rune_root.join("qa-1122334455667788.host.lock"), b"").unwrap();
    fs::write(qa_state.join("workspace-file-drafts.json"), b"{}").unwrap();
    fs::write(dev_dir.join("state.json"), b"{\"ok\":true}").unwrap();
    fs::write(qa_dir.join("state.json"), b"{\"qa\":1}").unwrap();

    let list = || list_in_roots(&roots, &selection, "dev", current, true, None);
    let listed = list();
    assert_eq!(listed.current.name, "dev");
    assert!(listed.current.size_bytes > 0);
    assert_eq!(listed.profiles.len(), 2);
    let qa = listed.profiles.iter().find(|row| row.name == "qa").unwrap();
    assert!(!qa.selectable);
    assert_eq!(qa.status, ProfileStatus::Available);

    assert_eq!(
        delete_in_roots(&roots, current, &format!("scope:{scope}")),
        DeleteOutcome::Failed
    );
    let mut entries_removed = Vec::new();
    for id in [scope.as_str(), "qa-1122334455667788", "qa-1122334455667788"] {
        delete_scope(&roots, current, &format!("scope:{id}"), |folder| {
            entries_removed.push(folder.to_path_buf())
        });
    }
    // Only the deletion that happened takes its folder's login entry with it.
    assert_eq!(entries_removed, [qa_dir.clone()]);
    assert!(!qa_dir.exists());
    assert!(!qa_state.exists());
    assert!(dev_dir.exists());
    assert_eq!(
        delete_in_roots(&roots, current, "scope:remote-1234567890abcdef"),
        DeleteOutcome::Missing
    );
    assert!(remote_state.exists());

    // Active Chromium/WebView2/election/running markers must be reported InUse and refused.
    let live_dir = roots.electron_base.join("scopes/live-0011223344556677");
    fs::create_dir_all(&live_dir).unwrap();
    fs::write(live_dir.join("lockfile"), b"").unwrap();
    assert_eq!(dir_in_use(&live_dir), ProfileStatus::InUse);
    assert_eq!(
        delete_in_roots(&roots, current, "scope:live-0011223344556677"),
        DeleteOutcome::InUse
    );
    assert!(live_dir.exists());

    let webview_live = roots
        .webview_root
        .join("scopes/wv-0011223344556677/browser/shared-v1/EBWebView");
    fs::create_dir_all(&webview_live).unwrap();
    fs::write(webview_live.join("lockfile"), b"").unwrap();
    assert_eq!(
        delete_in_roots(&roots, current, "scope:wv-0011223344556677"),
        DeleteOutcome::InUse
    );

    // Electron `client-state/election` participant marker must block deletion (B1).
    let election_dir = roots
        .electron_base
        .join("scopes/el-1234567890abcdef/client-state/election");
    fs::create_dir_all(&election_dir).unwrap();
    fs::write(election_dir.join("participant.1.json"), b"{}").unwrap();
    assert_eq!(
        delete_in_roots(&roots, current, "scope:el-1234567890abcdef"),
        DeleteOutcome::InUse
    );

    // Tauri per-scope lock directory (`ai.neuralnomads.codenomad.client.scope.s<hash>`)
    // must mark the profile InUse and refuse deletion even when Electron/WebView dirs are clean (B1).
    let tauri_scope_electron = roots.electron_base.join("scopes/mac-aabbccddeeff0011");
    let tauri_lock_dir = roots
        .tauri_data_parent
        .join("ai.neuralnomads.codenomad.client.scope.saabbccddeeff0011");
    fs::create_dir_all(&tauri_scope_electron).unwrap();
    fs::create_dir_all(&tauri_lock_dir).unwrap();
    fs::write(
        tauri_lock_dir.join("client-state.running.99.host.lock"),
        b"",
    )
    .unwrap();
    let listed_tauri = list();
    let mac_entry = listed_tauri
        .profiles
        .iter()
        .find(|p| p.id == "scope:mac-aabbccddeeff0011")
        .expect("mac scope listed");
    assert_eq!(mac_entry.status, ProfileStatus::InUse);
    assert_eq!(
        delete_in_roots(&roots, current, "scope:mac-aabbccddeeff0011"),
        DeleteOutcome::InUse
    );
    assert!(tauri_scope_electron.exists());

    // Unrecognized directories inside scopes/ must be ignored on list and refused on delete (M4).
    let backup_dir = roots.electron_base.join("scopes/backup");
    fs::create_dir_all(&backup_dir).unwrap();
    fs::write(backup_dir.join("keep.txt"), b"keep").unwrap();
    let listed_with_backup = list();
    assert!(
        listed_with_backup
            .profiles
            .iter()
            .all(|p| p.name != "backup")
    );
    assert_eq!(
        delete_in_roots(&roots, current, "scope:backup"),
        DeleteOutcome::Failed
    );
    assert!(backup_dir.exists());

    assert_eq!(
        delete_in_roots(&roots, current, "scope:C:evil"),
        DeleteOutcome::Failed
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn desktop_roots_ignore_empty_and_relative_env_paths() {
    let home = if cfg!(windows) {
        PathBuf::from(r"C:\Users\Alice")
    } else {
        PathBuf::from("/home/alice")
    };
    for bad in ["", "relative/dir"] {
        let (electron_base, local, tauri_parent) =
            desktop_roots_with(&home, |_| Some(PathBuf::from(bad)));
        assert!(
            electron_base.is_absolute(),
            "electron_base must stay absolute for {bad:?}, got {}",
            electron_base.display()
        );
        assert!(
            local.is_absolute(),
            "local must stay absolute for {bad:?}, got {}",
            local.display()
        );
        assert!(
            tauri_parent.is_absolute(),
            "tauri_parent must stay absolute for {bad:?}, got {}",
            tauri_parent.display()
        );
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                electron_base,
                home.join("AppData/Roaming").join("CodeNomad")
            );
            assert_eq!(local, home.join("AppData/Local"));
            assert_eq!(tauri_parent, home.join("AppData/Roaming"));
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            assert_eq!(electron_base, home.join(".config").join("CodeNomad"));
            assert_eq!(local, home.join(".local/share"));
            assert_eq!(tauri_parent, home.join(".local/share"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let custom_roaming = PathBuf::from(r"D:\Profiles\Roaming");
        let custom_local = PathBuf::from(r"D:\Profiles\Local");
        let (electron_base, local, tauri_parent) = desktop_roots_with(&home, |name| match name {
            "APPDATA" => Some(custom_roaming.clone()),
            "LOCALAPPDATA" => Some(custom_local.clone()),
            _ => None,
        });
        assert_eq!(electron_base, custom_roaming.join("CodeNomad"));
        assert_eq!(local, custom_local);
        assert_eq!(tauri_parent, custom_roaming);
    }
}

#[test]
fn relaunch_command_clears_handoff_and_appimage_env_while_preserving_config() {
    let exe = Path::new("/opt/codenomad/codenomad-rune");
    let config = Path::new("/home/alice/.config/codenomad/config.yaml");
    let envs_of = |appimage| {
        let command = relaunch_command(exe, config, appimage);
        assert_eq!(command.get_program(), exe.as_os_str());
        command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|s| s.to_os_string()),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };

    let appimage_envs = envs_of(true);
    assert_eq!(
        appimage_envs.get("CLI_CONFIG"),
        Some(&Some(config.as_os_str().to_os_string()))
    );
    for key in [
        "RUNE_RESTORE_PROFILE",
        "RUNE_AUTOMATION_PROFILE",
        "CODENOMAD_AUTOMATION_RELAUNCH",
        "APPIMAGE",
        "APPDIR",
        "ARGV0",
        "OWD",
    ] {
        assert_eq!(
            appimage_envs.get(key),
            Some(&None),
            "{key} must be explicitly removed from AppImage relaunch environment"
        );
    }

    let plain_envs = envs_of(false);
    assert_eq!(
        plain_envs.get("CLI_CONFIG"),
        Some(&Some(config.as_os_str().to_os_string()))
    );
    for key in [
        "RUNE_RESTORE_PROFILE",
        "RUNE_AUTOMATION_PROFILE",
        "CODENOMAD_AUTOMATION_RELAUNCH",
    ] {
        assert_eq!(
            plain_envs.get(key),
            Some(&None),
            "{key} must be explicitly removed from non-AppImage relaunch environment"
        );
    }
    for key in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        assert_eq!(
            plain_envs.get(key),
            None,
            "{key} must not be removed for non-AppImage relaunch"
        );
    }
}

#[cfg(all(not(mobile), not(target_os = "linux")))]
#[test]
fn non_linux_relaunch_ignores_appimage_env() {
    let exe = PathBuf::from(r"C:\Apps\CodeNomad\codenomad-rune.exe");
    let (resolved, appimage) = resolve_relaunch_executable(
        exe.clone(),
        Some(std::ffi::OsStr::new("/opt/CodeNomad.AppImage")),
        Some(std::ffi::OsStr::new("/tmp/.mount_CodeNo")),
    );
    assert_eq!(resolved, exe);
    assert!(!appimage);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_appimage_relaunch_validates_appdir_containment_paths_and_execute_bits() {
    use std::{
        ffi::OsStr,
        os::unix::fs::{PermissionsExt, symlink},
    };

    let base = fs::canonicalize(std::env::temp_dir()).unwrap();
    let root = base.join(format!(
        "rune-appimage-relaunch-{}",
        codenomad_client::http::client_id().unwrap()
    ));
    let appdir = root.join("mount");
    let bin_dir = appdir.join("usr/bin");
    let outside_dir = root.join("outside");
    let bundle_dir = root.join("bundle");
    let nested_dir = bundle_dir.join("sub");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    fs::create_dir_all(&nested_dir).unwrap();

    let inside_exe = bin_dir.join("codenomad-rune");
    let outside_exe = outside_dir.join("codenomad-rune");
    let valid_appimage = bundle_dir.join("CodeNomad.AppImage");
    let non_exec_appimage = bundle_dir.join("CodeNomad-noexec.AppImage");
    for path in [
        &inside_exe,
        &outside_exe,
        &valid_appimage,
        &non_exec_appimage,
    ] {
        fs::write(path, b"#!/bin/sh\n").unwrap();
    }
    fs::set_permissions(&valid_appimage, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&non_exec_appimage, fs::Permissions::from_mode(0o644)).unwrap();

    let symlink_file = bundle_dir.join("link.AppImage");
    symlink(&valid_appimage, &symlink_file).unwrap();
    let symlink_parent = root.join("link-bundle");
    symlink(&bundle_dir, &symlink_parent).unwrap();
    let through_symlink_parent = symlink_parent.join("CodeNomad.AppImage");
    let with_parent_dir = nested_dir.join("../CodeNomad.AppImage");
    let dir_as_appimage = bundle_dir.join("dir.AppImage");
    fs::create_dir_all(&dir_as_appimage).unwrap();

    // Valid AppImage: APPDIR set, current_exe inside APPDIR, plain executable regular file.
    assert_eq!(
        resolve_relaunch_executable(
            inside_exe.clone(),
            Some(valid_appimage.as_os_str()),
            Some(appdir.as_os_str()),
        ),
        (valid_appimage.clone(), true)
    );

    // Missing or empty APPDIR -> rejected.
    for bad_appdir in [
        None,
        Some(OsStr::new("")),
        Some(OsStr::new("relative/mount")),
    ] {
        assert_eq!(
            resolve_relaunch_executable(
                inside_exe.clone(),
                Some(valid_appimage.as_os_str()),
                bad_appdir,
            ),
            (inside_exe.clone(), false)
        );
    }
    let appdir_with_dotdot = root.join("bundle/../mount");
    assert_eq!(
        resolve_relaunch_executable(
            inside_exe.clone(),
            Some(valid_appimage.as_os_str()),
            Some(appdir_with_dotdot.as_os_str()),
        ),
        (inside_exe.clone(), false)
    );

    // Non-AppImage binary outside APPDIR (e.g. started from an AppImage terminal) -> rejected.
    assert_eq!(
        resolve_relaunch_executable(
            outside_exe.clone(),
            Some(valid_appimage.as_os_str()),
            Some(appdir.as_os_str()),
        ),
        (outside_exe.clone(), false)
    );

    // Relative, '..', symlink file, symlink parent, directory, non-executable -> all rejected.
    let relative_appimage = PathBuf::from("CodeNomad.AppImage");
    for bad_appimage in [
        &relative_appimage,
        &with_parent_dir,
        &symlink_file,
        &through_symlink_parent,
        &dir_as_appimage,
        &non_exec_appimage,
    ] {
        assert_eq!(
            resolve_relaunch_executable(
                inside_exe.clone(),
                Some(bad_appimage.as_os_str()),
                Some(appdir.as_os_str()),
            ),
            (inside_exe.clone(), false),
            "expected rejection for {}",
            bad_appimage.display()
        );
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn default_profile_metrics_include_rune_state_whether_active_or_listed_as_other() {
    let root = std::env::temp_dir().join(format!(
        "rune-default-profile-metrics-{}",
        codenomad_client::http::client_id().unwrap()
    ));
    let roots = Roots {
        electron_base: root.join("electron"),
        webview_root: root.join("local/ai.neuralnomads.codenomad.client-v2"),
        tauri_data_parent: root.join("tauri-data"),
    };
    let selection = Selection::new(
        None,
        &root,
        &root,
        roots.electron_base.clone(),
        &roots.tauri_data_parent,
    );
    // When webview_root contains only scopes/ and no default Rune state exists,
    // scopes/ must not seed default profile size or timestamps.
    let scoped_webview = roots
        .webview_root
        .join("scopes/dev-0123456789abcdef/browser/shared-v1");
    fs::create_dir_all(&scoped_webview).unwrap();
    fs::write(scoped_webview.join("cache.bin"), vec![b'x'; 4096]).unwrap();
    assert_eq!(measure_default_profile(&roots), (0, true, None, None));

    // On case-insensitive platforms, uppercase SCOPES/ is also skipped cleanly.
    #[cfg(any(windows, target_os = "macos"))]
    {
        fs::remove_dir_all(roots.webview_root.join("scopes")).unwrap();
        let upper_scoped = roots
            .webview_root
            .join("SCOPES/dev-0123456789abcdef/browser/shared-v1");
        fs::create_dir_all(&upper_scoped).unwrap();
        fs::write(upper_scoped.join("cache.bin"), vec![b'y'; 2048]).unwrap();
        assert_eq!(measure_default_profile(&roots), (0, true, None, None));
    }

    let default_rune = roots.rune_state_root().join("default");
    let default_webview = roots.webview_root.join("browser/shared-v1");
    fs::create_dir_all(&default_rune).unwrap();
    fs::create_dir_all(&default_webview).unwrap();
    let rune_payload = b"{\"tabs\":[\"default-state\"]}";
    let webview_payload = b"default-webview-data";
    fs::write(default_rune.join("state.json"), rune_payload).unwrap();
    fs::write(default_webview.join("cache.bin"), webview_payload).unwrap();

    let expected_size = (rune_payload.len() + webview_payload.len()) as u64;

    let active_default = list_in_roots(&roots, &selection, DEFAULT_PROFILE_KEY, None, false, None);
    assert_eq!(active_default.current.name, DEFAULT_PROFILE_NAME);
    assert_eq!(active_default.current.size_bytes, expected_size);
    assert!(active_default.current.size_complete);
    assert!(active_default.current.last_used_at_ms.is_some());

    let dev_scope = selection.scope_dir("dev").unwrap();
    let other_default = list_in_roots(
        &roots,
        &selection,
        "dev",
        Some(dev_scope.as_str()),
        false,
        None,
    );
    let default_row = other_default
        .profiles
        .iter()
        .find(|row| row.id == "default")
        .expect("default profile listed in others");
    assert_eq!(default_row.size_bytes, expected_size);
    assert!(default_row.size_complete);
    assert!(default_row.last_used_at_ms.is_some());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn default_profile_metrics_reject_linked_rune_state_ancestors_and_leaf() {
    fn create_dir_link(link: &Path, target: &Path) {
        #[cfg(windows)]
        {
            use std::{
                os::windows::process::CommandExt,
                process::{Command, Stdio},
            };
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let output = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .expect("run mklink /J");
            assert!(
                output.status.success(),
                "mklink /J failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).expect("create dir symlink");
        }
    }

    fn remove_dir_link(link: &Path) {
        #[cfg(windows)]
        let _ = fs::remove_dir(link);
        #[cfg(unix)]
        let _ = fs::remove_file(link);
    }

    let root = std::env::temp_dir().join(format!(
        "rune-default-profile-links-{}",
        codenomad_client::http::client_id().unwrap()
    ));
    let outside = root.join("outside");
    let outside_rune = outside.join("rune");
    let outside_default = outside_rune.join("default");
    fs::create_dir_all(&outside_default).unwrap();
    fs::write(outside_default.join("secret.bin"), vec![b's'; 512]).unwrap();

    let make_roots = |case: &str| {
        let local = root.join(case).join("local");
        fs::create_dir_all(&local).unwrap();
        Roots {
            electron_base: root.join(case).join("electron"),
            webview_root: local.join("ai.neuralnomads.codenomad.client-v2"),
            tauri_data_parent: root.join(case).join("tauri-data"),
        }
    };

    // 1. Intermediate `CodeNomad` is a symlink/junction pointing outside the profile.
    let roots_codenomad = make_roots("linked-codenomad");
    let codenomad_link = roots_codenomad.webview_root.with_file_name("CodeNomad");
    create_dir_link(&codenomad_link, &outside);
    assert_eq!(
        measure_default_profile(&roots_codenomad),
        (0, false, None, None)
    );
    remove_dir_link(&codenomad_link);

    // 2. Intermediate `CodeNomad/rune` is a symlink/junction pointing outside the profile.
    let roots_rune = make_roots("linked-rune");
    let rune_link = roots_rune.rune_state_root();
    fs::create_dir_all(rune_link.parent().unwrap()).unwrap();
    create_dir_link(&rune_link, &outside_rune);
    let wv_dir = roots_rune.webview_root.join("browser").join("shared-v1");
    fs::create_dir_all(&wv_dir).unwrap();
    let wv_file = wv_dir.join("cache.bin");
    fs::write(&wv_file, b"local-wv").unwrap();
    let (sz, complete, created, last_used) = measure_default_profile(&roots_rune);
    assert_eq!(sz, 8);
    assert!(!complete);
    if fs::symlink_metadata(&wv_file)
        .and_then(|meta| meta.created())
        .is_ok()
    {
        assert!(created.is_some());
    }
    assert!(last_used.is_some());
    remove_dir_link(&rune_link);

    // 3. Leaf `CodeNomad/rune/default` is a symlink/junction pointing outside the profile.
    let roots_leaf = make_roots("linked-leaf");
    let rune_root = roots_leaf.rune_state_root();
    fs::create_dir_all(&rune_root).unwrap();
    let leaf_link = rune_root.join("default");
    create_dir_link(&leaf_link, &outside_default);
    assert_eq!(measure_default_profile(&roots_leaf), (0, false, None, None));
    remove_dir_link(&leaf_link);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn formats_profile_sizes_for_en_and_fr() {
    assert_eq!(format_size(512, "en"), "512 B");
    assert_eq!(format_size(512, "fr"), "512 o");
    assert_eq!(format_size(1_500_000, "en"), "1.5 MB");
    assert_eq!(format_size(1_500_000, "fr"), "1,5 Mo");
}
