use super::*;
use std::{
    collections::HashSet,
    sync::{Arc, Barrier},
    thread,
};

fn create_fake_bundle(dir: &Path, bin_bytes: &[u8], ui_html: &str, plugin_js: &str) -> PathBuf {
    fs::create_dir_all(dir.join("public").join("snippets").join("mod")).unwrap();
    fs::create_dir_all(dir.join("plugins").join("codenomad")).unwrap();
    let exe = dir.join(SERVER_BIN_NAME);
    fs::write(&exe, bin_bytes).unwrap();
    fs::write(dir.join("public").join("index.html"), ui_html).unwrap();
    fs::write(dir.join("public").join("snippets").join("mod").join("inline.js"), "export {}").unwrap();
    fs::write(dir.join("plugins").join("codenomad").join("plugin.mjs"), plugin_js).unwrap();
    exe
}

fn write_owned_unit(unit_file: &Path, exe: &Path) {
    let exe_str = exe.to_string_lossy();
    let cond = exe_str.replace('%', "%%");
    let exec = exe_str.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
    let content = format!(
        "[Unit]\n{SERVER_UNIT_DESCRIPTION}ConditionPathExists={cond}\n\n[Service]\nType=simple\nExecStart=\"{exec}\" \"serve\" \"--desktop-daemon\"\n"
    );
    fs::write(unit_file, content).unwrap();
}

#[test]
fn appimage_detection_requires_exe_inside_non_root_appdir_or_known_temp_prefix() {
    let root = crate::shared::test_dir("appimage-detect");
    let real_appdir = root.join("mounted-app");
    let inside_exe = real_appdir.join("usr").join("bin").join(SERVER_BIN_NAME);
    let outside_exe = root.join("system").join("usr").join("bin").join(SERVER_BIN_NAME);
    fs::create_dir_all(inside_exe.parent().unwrap()).unwrap();
    fs::create_dir_all(outside_exe.parent().unwrap()).unwrap();
    fs::write(&inside_exe, b"bin").unwrap();
    fs::write(&outside_exe, b"bin").unwrap();

    // Non-AppImage binary with inherited APPDIR from another AppImage must NOT match.
    assert!(!is_appimage_exe(&outside_exe, Some(real_appdir.as_os_str())));
    // Root APPDIR ("/") must NOT match arbitrary executables.
    assert!(!is_appimage_exe(&outside_exe, Some(OsStr::new("/"))));
    // Relative or parent-traversal APPDIR must NOT match.
    assert!(!is_appimage_exe(&inside_exe, Some(OsStr::new("relative/appdir"))));
    assert!(!is_appimage_exe(&inside_exe, Some(real_appdir.join("..").join("mounted-app").as_os_str())));
    // Real executable inside canonical non-root APPDIR matches.
    assert!(is_appimage_exe(&inside_exe, Some(real_appdir.as_os_str())));
    // Temporary mount and extract-and-run prefixes match even without APPDIR.
    assert!(is_appimage_exe(Path::new("/tmp/.mount_CodeNomad123/usr/bin/codenomad-rs"), None));
    assert!(is_appimage_exe(Path::new("/tmp/appimage_extracted_0123456789abcdef/usr/bin/codenomad-rs"), None));
    assert!(!is_appimage_exe(Path::new("/usr/bin/codenomad-rs"), None));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn proc_exe_matching_handles_deleted_suffix_and_avoids_prefix_collision() {
    let v1 = Path::new("/var/home/u/.local/share/CodeNomad/server/versions/v-1");
    let v10 = Path::new("/var/home/u/.local/share/CodeNomad/server/versions/v-10");
    let legacy = Path::new("/var/home/u/.local/share/CodeNomad/bin/codenomad-rs");

    assert!(proc_exe_matches_target(&v1.join(SERVER_BIN_NAME), v1));
    assert!(proc_exe_matches_target(
        Path::new("/var/home/u/.local/share/CodeNomad/server/versions/v-1/codenomad-rs (deleted)"),
        v1,
    ));
    assert!(!proc_exe_matches_target(&v10.join(SERVER_BIN_NAME), v1));
    assert!(!proc_exe_matches_target(
        Path::new("/var/home/u/.local/share/CodeNomad/server/versions/v-10/codenomad-rs (deleted)"),
        v1,
    ));
    assert!(proc_exe_matches_target(
        Path::new("/var/home/u/.local/share/CodeNomad/bin/codenomad-rs (deleted)"),
        legacy,
    ));
}

#[test]
fn stages_complete_payload_with_private_permissions_and_home_fallback() {
    let root = crate::shared::test_dir("appimage-stage-complete");
    let src = root.join("appdir").join("usr").join("bin");
    let xdg = root.join("xdg-data");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    let version_dir = staged.parent().unwrap();
    assert!(version_dir.starts_with(&guard.versions_dir));
    assert!(is_staged_exe(&staged, Some(xdg.as_os_str()), None));
    assert_eq!(fs::read(&staged).unwrap(), b"server-v1");
    assert_eq!(fs::read_to_string(version_dir.join("public").join("index.html")).unwrap(), "<html>v1</html>");
    assert_eq!(
        fs::read_to_string(version_dir.join("public").join("snippets").join("mod").join("inline.js")).unwrap(),
        "export {}"
    );
    assert_eq!(
        fs::read_to_string(version_dir.join("plugins").join("codenomad").join("plugin.mjs")).unwrap(),
        "export default 1;"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&guard.base.join("CodeNomad").join("server")), 0o700);
        assert_eq!(mode(&guard.versions_dir), 0o700);
        assert_eq!(mode(version_dir), 0o700);
        assert_eq!(mode(&version_dir.join("public")), 0o700);
        assert_eq!(mode(&version_dir.join("plugins")), 0o700);
        assert_eq!(mode(&staged), 0o700);
        assert_eq!(mode(&version_dir.join("public").join("index.html")), 0o600);
        assert_eq!(mode(&version_dir.join("plugins").join("codenomad").join("plugin.mjs")), 0o600);
    }

    // Relative XDG_DATA_HOME falls back to HOME/.local/share.
    let home = root.join("home");
    let guard_home =
        StageGuard::acquire(Some(OsStr::new("relative/xdg")), Some(home.as_os_str()), LOCK_TIMEOUT).unwrap();
    let staged_home = stage_payload_locked_with(&exe, &guard_home.versions_dir, true, |_| false).unwrap();
    let expected_root = dunce::canonicalize(home.join(".local").join("share")).unwrap();
    assert!(staged_home.starts_with(expected_root.join("CodeNomad").join("server").join("versions")));

    // Missing public/ or plugins/ is refused rather than staging a broken binary.
    let incomplete_src = root.join("incomplete");
    fs::create_dir_all(&incomplete_src).unwrap();
    let bare_exe = incomplete_src.join(SERVER_BIN_NAME);
    fs::write(&bare_exe, b"bare").unwrap();
    assert!(stage_payload_locked_with(&bare_exe, &guard.versions_dir, true, |_| false).is_err());

    drop(guard_home);
    drop(guard);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn repairs_corruption_in_binary_public_or_plugins_unless_in_use() {
    let root = crate::shared::test_dir("appimage-stage-repair");
    let src = root.join("app");
    let xdg = root.join("xdg");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    let version_dir = staged.parent().unwrap().to_path_buf();

    // Leftover .tmp-* / .broken-* entries are cleaned right before staging.
    let stale_tmp = guard.versions_dir.join(".tmp-leftover");
    let stale_broken = guard.versions_dir.join(".broken-leftover");
    fs::create_dir_all(&stale_tmp).unwrap();
    fs::create_dir_all(&stale_broken).unwrap();

    // 1. Corrupt the staged binary -> refused while in use, repaired once idle.
    fs::write(&staged, b"corrupt").unwrap();
    assert!(stage_payload_locked_with(&exe, &guard.versions_dir, true, |p| p == version_dir).is_err());
    assert!(!stale_tmp.exists() && !stale_broken.exists());
    let repaired = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    assert_eq!(repaired, staged);
    assert_eq!(fs::read(&staged).unwrap(), b"server-v1");

    // 2. Truncate an arbitrary nested public/ file -> repaired.
    let nested_public = version_dir.join("public").join("snippets").join("mod").join("inline.js");
    fs::write(&nested_public, b"").unwrap();
    stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    assert_eq!(fs::read_to_string(&nested_public).unwrap(), "export {}");

    // 3. Corrupt a plugins/ file -> repaired.
    let plugin = version_dir.join("plugins").join("codenomad").join("plugin.mjs");
    fs::write(&plugin, b"truncated").unwrap();
    stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "export default 1;");

    // 4. Re-check is_in_use right before rename away: becomes busy after staging temp copy.
    fs::write(&plugin, b"corrupt-again").unwrap();
    let checks = std::cell::Cell::new(0u32);
    let err = stage_payload_locked_with(&exe, &guard.versions_dir, true, |p| {
        if p == version_dir {
            let n = checks.get();
            checks.set(n + 1);
            return n >= 1;
        }
        false
    });
    assert!(err.is_err());
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "corrupt-again");

    // 5. Re-check is_in_use before deleting renamed .broken-* folder: keep .broken-* while in use.
    stage_payload_locked_with(&exe, &guard.versions_dir, true, |p| {
        p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(BROKEN_DIR_PREFIX))
    })
    .unwrap();
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "export default 1;");
    assert!(
        fs::read_dir(&guard.versions_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(BROKEN_DIR_PREFIX)),
        "busy .broken-* directory must not be deleted while in use"
    );
    // Once idle, a subsequent staging pass cleans the leftover .broken-* directory.
    stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    assert!(
        !fs::read_dir(&guard.versions_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(BROKEN_DIR_PREFIX))
    );

    drop(guard);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cleanup_respects_unit_referenced_version_running_servers_and_foreign_files() {
    let root = crate::shared::test_dir("appimage-stage-cleanup");
    let src1 = root.join("app1");
    let src2 = root.join("app2");
    let xdg = root.join("xdg");
    let unit_file = root.join("codenomad-server-login.service");
    let exe1 = create_fake_bundle(&src1, b"server-v1", "<html>v1</html>", "export default 1;");
    let exe2 = create_fake_bundle(&src2, b"server-v2", "<html>v2</html>", "export default 2;");

    let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let staged1 = stage_payload_locked_with(&exe1, &guard.versions_dir, true, |_| false).unwrap();
    let staged2 = stage_payload_locked_with(&exe2, &guard.versions_dir, true, |_| false).unwrap();
    let v1_dir = staged1.parent().unwrap().to_path_buf();
    let v2_dir = staged2.parent().unwrap().to_path_buf();

    // Plant a foreign folder in versions/ and a foreign file in bin/ alongside legacy codenomad-rs.
    let foreign_dir = guard.versions_dir.join("custom-user-dir");
    fs::create_dir_all(&foreign_dir).unwrap();
    let legacy_dir = guard.base.join("CodeNomad").join("bin");
    let legacy_bin = legacy_dir.join(SERVER_BIN_NAME);
    let foreign_bin = legacy_dir.join("user-tool");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(&legacy_bin, b"old-bin").unwrap();
    fs::write(&foreign_bin, b"keep-me").unwrap();

    // Unit names v1 -> cleanup called by another process for v2 MUST preserve v1.
    write_owned_unit(&unit_file, &staged1);
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), Some(&staged2), |_| false).unwrap();
    assert!(v1_dir.is_dir(), "unit-referenced version must survive cleanup");
    assert!(v2_dir.is_dir());
    assert!(foreign_dir.is_dir());
    assert!(foreign_bin.is_file());
    assert!(!legacy_bin.exists());

    // Re-create legacy binary and point the unit to legacy binary -> cleanup preserves legacy binary.
    fs::write(&legacy_bin, b"old-bin").unwrap();
    write_owned_unit(&unit_file, &legacy_bin);
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), Some(&staged2), |_| false).unwrap();
    assert!(legacy_bin.is_file(), "unit-referenced legacy bin must survive cleanup");
    assert!(!v1_dir.exists());

    // Malformed / unparseable unit file -> cleanup deletes NOTHING.
    let staged1_again = stage_payload_locked_with(&exe1, &guard.versions_dir, true, |_| false).unwrap();
    let v1_again_dir = staged1_again.parent().unwrap().to_path_buf();
    fs::write(&unit_file, "unparseable garbage").unwrap();
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), Some(&staged2), |_| false).unwrap();
    assert!(v1_again_dir.is_dir());
    assert!(legacy_bin.is_file());

    // Unit now points to v2 -> cleanup removes unused v1 and unused legacy binary, keeping foreign files.
    write_owned_unit(&unit_file, &staged2);
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), Some(&staged2), |_| false).unwrap();
    assert!(!v1_again_dir.exists());
    assert!(!legacy_bin.exists());
    assert!(v2_dir.is_dir());
    assert!(foreign_dir.is_dir());
    assert!(foreign_bin.is_file());

    // Running version and running legacy binary both survive cleanup even when not named by the unit.
    let staged1_running = stage_payload_locked_with(&exe1, &guard.versions_dir, true, |_| false).unwrap();
    let v1_running_dir = staged1_running.parent().unwrap().to_path_buf();
    fs::write(&legacy_bin, b"old-bin-running").unwrap();
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), Some(&staged2), |p| {
        p == v1_running_dir || p == legacy_bin
    })
    .unwrap();
    assert!(v1_running_dir.is_dir(), "running version must survive cleanup");
    assert!(legacy_bin.is_file(), "running legacy binary must survive cleanup");

    // Another folder's unit beside the default one keeps its copy, also without the default unit.
    let other_unit = root.join("codenomad-server-login-0123456789abcdef.service");
    write_owned_unit(&other_unit, &staged2);
    fs::remove_file(&unit_file).unwrap();
    cleanup_unused_locked_with(&guard.base, Some(&unit_file), None, |_| false).unwrap();
    assert!(v2_dir.is_dir(), "another folder's version must survive cleanup");
    fs::remove_file(&other_unit).unwrap();

    // A folder's unit that cannot be parsed stops the cleanup; other files named alike do not.
    fs::write(root.join("missing-backup.service"), "garbage").unwrap();
    fs::write(root.join("missing-0123456789abcdef.service"), "[Unit]\nDescription=other\n").unwrap();
    let broken = root.join("missing-fedcba9876543210.service");
    fs::write(&broken, format!("[Unit]\n{SERVER_UNIT_DESCRIPTION}")).unwrap();
    cleanup_unused_locked_with(&guard.base, Some(&root.join("missing.service")), None, |_| false).unwrap();
    assert!(v2_dir.is_dir(), "an unparsed unit of ours must stop the cleanup");
    fs::remove_file(&broken).unwrap();

    // Cleanup with no unit file removes all idle versions and legacy binary, keeping foreign files.
    let missing_unit = root.join("missing.service");
    cleanup_unused_locked_with(&guard.base, Some(&missing_unit), None, |_| false).unwrap();
    assert!(!v1_running_dir.exists());
    assert!(!v2_dir.exists());
    assert!(!legacy_bin.exists());
    assert!(foreign_dir.is_dir());
    assert!(foreign_bin.is_file());

    drop(guard);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn lock_selection_covers_staged_exe_without_appdir_and_existing_server_root() {
    let root = crate::shared::test_dir("appimage-stage-lock-select");
    let src = root.join("app");
    let xdg = root.join("xdg with spaces");
    let fresh_xdg = root.join("fresh-xdg");
    let pkg_exe = root.join("usr").join("bin").join(SERVER_BIN_NAME);
    fs::create_dir_all(pkg_exe.parent().unwrap()).unwrap();
    fs::write(&pkg_exe, b"pkg-bin").unwrap();
    fs::create_dir_all(&fresh_xdg).unwrap();

    // Pure non-AppImage install without CodeNomad/server does NOT take the lock or create anything.
    assert!(!needs_stage_lock(&pkg_exe, None, Some(fresh_xdg.as_os_str()), None));
    assert!(!fresh_xdg.join("CodeNomad").exists());

    // Stage a payload into an XDG path containing spaces.
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");
    let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    drop(guard);

    // Staged server running without APPDIR takes the lock.
    assert!(is_staged_exe(&staged, Some(xdg.as_os_str()), None));
    assert!(is_per_user_appimage_copy(&staged, Some(xdg.as_os_str()), None));
    assert!(!is_per_user_appimage_copy(&pkg_exe, Some(xdg.as_os_str()), None));
    let legacy_bin = xdg.join("CodeNomad").join("bin").join(SERVER_BIN_NAME);
    fs::create_dir_all(legacy_bin.parent().unwrap()).unwrap();
    fs::write(&legacy_bin, b"old-appimage").unwrap();
    assert!(is_per_user_appimage_copy(&legacy_bin, Some(xdg.as_os_str()), None));
    // An AppImage update, another copy and a package install take a copy's entry over; a dev build does not.
    let replaces = |target: &Path, exe: &Path, appdir: Option<&OsStr>| {
        replaces_per_user_copy(target, exe, appdir, Some(xdg.as_os_str()), None)
    };
    let mount = Path::new("/tmp/.mount_new/usr/bin/codenomad-rs");
    for copy in [&staged, &legacy_bin] {
        assert!(replaces(copy, mount, None));
        assert!(replaces(copy, &staged, None));
        assert!(replaces(copy, Path::new("/usr/bin/codenomad-rs"), None));
        assert!(replaces(copy, Path::new("/opt/CodeNomad/codenomad-rs"), None));
        assert!(!replaces(copy, &root.join("target").join("debug").join(SERVER_BIN_NAME), None));
    }
    assert!(!replaces(&pkg_exe, mount, None));
    assert!(needs_stage_lock(&staged, None, Some(xdg.as_os_str()), None));
    // Package install moving away from AppImage takes the lock because CodeNomad/server exists.
    assert!(needs_stage_lock(&pkg_exe, None, Some(xdg.as_os_str()), None));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn concurrent_staging_and_lock_timeout_behave_safely() {
    let root = crate::shared::test_dir("appimage-stage-concurrent");
    let src = root.join("app");
    let xdg = root.join("xdg");
    let exe = create_fake_bundle(&src, &vec![b'A'; 128 * 1024], "<html>ok</html>", "export default 'ok';");

    let threads = 6;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let barrier = Arc::clone(&barrier);
        let exe = exe.clone();
        let xdg = xdg.clone();
        handles.push(thread::spawn(move || {
            barrier.wait();
            let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
            stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap()
        }));
    }
    let results: HashSet<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.len(), 1);

    // Holding the lock causes a bounded try_lock timeout for a second waiter.
    let held = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let err = StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_millis(120)).err().unwrap();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    drop(held);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn linked_container_folders_work_and_nothing_behind_a_link_is_deleted() {
    let root = crate::shared::test_dir("appimage-stage-symlinks");
    let src = root.join("app");
    #[cfg_attr(not(unix), allow(unused_variables))]
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    // Regular file at CodeNomad/server cannot hold a directory.
    let blocked_file = root.join("xdg-file");
    fs::create_dir_all(blocked_file.join("CodeNomad")).unwrap();
    fs::write(blocked_file.join("CodeNomad").join("server"), b"not-a-dir").unwrap();
    assert!(StageGuard::acquire(Some(blocked_file.as_os_str()), None, LOCK_TIMEOUT).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // 1. Symlinked HOME (e.g. /home -> /var/home) canonicalizes cleanly while staging succeeds.
        let real_home = root.join("var-home").join("u");
        let link_home = root.join("home-link");
        fs::create_dir_all(&real_home).unwrap();
        symlink(&real_home, &link_home).unwrap();
        let guard = StageGuard::acquire(None, Some(link_home.as_os_str()), LOCK_TIMEOUT).unwrap();
        let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
        let canonical_real_home = dunce::canonicalize(&real_home).unwrap();
        assert!(staged.starts_with(&canonical_real_home));
        assert!(is_staged_exe(&staged, None, Some(link_home.as_os_str())));
        assert!(proc_exe_matches_target(&staged, staged.parent().unwrap()));
        drop(guard);

        // 2. Symlinked CodeNomad, CodeNomad/server, and CodeNomad/server/versions folders all work
        //    (e.g. user moved data onto another disk via a symlink) and resolve to canonical paths.
        for (label, level) in [("app", 0usize), ("server", 1), ("versions", 2)] {
            let xdg = root.join(format!("xdg-link-{label}"));
            let target_disk = root.join(format!("other-disk-{label}"));
            fs::create_dir_all(&target_disk).unwrap();
            match level {
                0 => {
                    fs::create_dir_all(&xdg).unwrap();
                    symlink(&target_disk, xdg.join("CodeNomad")).unwrap();
                }
                1 => {
                    fs::create_dir_all(xdg.join("CodeNomad")).unwrap();
                    symlink(&target_disk, xdg.join("CodeNomad").join("server")).unwrap();
                }
                _ => {
                    fs::create_dir_all(xdg.join("CodeNomad").join("server")).unwrap();
                    symlink(&target_disk, xdg.join("CodeNomad").join("server").join("versions")).unwrap();
                }
            }
            let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
            let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
            let canonical_disk = dunce::canonicalize(&target_disk).unwrap();
            assert!(staged.starts_with(&canonical_disk), "{label} symlink must resolve to real disk");
            assert!(is_staged_exe(&staged, Some(xdg.as_os_str()), None));
            assert!(needs_stage_lock(Path::new("/usr/bin/codenomad-rs"), None, Some(xdg.as_os_str()), None));
            // Cleanup through the linked container deletes unused real versions on the real disk.
            cleanup_unused_locked_with(&guard.base, None, None, |_| false).unwrap();
            assert!(!staged.exists());
            drop(guard);
        }

        // 3. Symlink where v-<hash> is expected: replace the link itself, never what it points to.
        let payload = PayloadManifest::inspect(&exe).unwrap();
        let xdg_v = root.join("xdg-link-version");
        let decoy = root.join("decoy-keep");
        let decoy_file = decoy.join("important.txt");
        fs::create_dir_all(&decoy).unwrap();
        fs::write(&decoy_file, b"keep-my-data").unwrap();

        let guard_v = StageGuard::acquire(Some(xdg_v.as_os_str()), None, LOCK_TIMEOUT).unwrap();
        let target_slot = guard_v.versions_dir.join(&payload.version_key);
        symlink(&decoy, &target_slot).unwrap();
        let staged_v = stage_payload_locked_with(&exe, &guard_v.versions_dir, true, |_| false).unwrap();
        assert_eq!(staged_v, target_slot.join(SERVER_BIN_NAME));
        assert!(!fs::symlink_metadata(&target_slot).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&decoy_file).unwrap(), b"keep-my-data");

        // 4. Cleanup never deletes through symlinks placed inside versions/ or bin/.
        symlink(&decoy, guard_v.versions_dir.join("v-linked-old")).unwrap();
        symlink(&decoy, guard_v.versions_dir.join(".tmp-linked")).unwrap();
        symlink(&decoy, guard_v.versions_dir.join(".broken-linked")).unwrap();
        let bin_dir = guard_v.base.join("CodeNomad").join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        symlink(&decoy_file, bin_dir.join(SERVER_BIN_NAME)).unwrap();
        cleanup_unused_locked_with(&guard_v.base, None, Some(&staged_v), |_| false).unwrap();
        assert_eq!(fs::read(&decoy_file).unwrap(), b"keep-my-data");
        assert!(fs::symlink_metadata(guard_v.versions_dir.join("v-linked-old")).is_ok());
        assert!(fs::symlink_metadata(bin_dir.join(SERVER_BIN_NAME)).is_ok());
        drop(guard_v);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unsupported_file_locking_falls_back_without_timeout_masking() {
    // Unsupported lock errors succeed with `has_lock == false` so staging proceeds without cleanup.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut unsupported_kinds =
        vec![io::Error::from(io::ErrorKind::Unsupported), io::Error::from(io::ErrorKind::InvalidInput)];
    #[cfg(unix)]
    unsupported_kinds.extend([
        io::Error::from_raw_os_error(libc::ENOTSUP),
        io::Error::from_raw_os_error(libc::EOPNOTSUPP),
        io::Error::from_raw_os_error(libc::ENOLCK),
        io::Error::from_raw_os_error(libc::EINVAL),
    ]);
    for err in unsupported_kinds {
        assert!(is_unsupported_lock_error(&err), "expected unsupported: {err:?}");
        let raw = err.raw_os_error();
        let kind = err.kind();
        let got = lock_with_timeout(Duration::from_millis(50), || {
            let e = raw.map(io::Error::from_raw_os_error).unwrap_or_else(|| io::Error::from(kind));
            Err(TryLockError::Error(e))
        });
        assert!(!got.unwrap());
    }

    // Real lock contention past timeout still returns TimedOut; real I/O errors still fail.
    let timed_out = lock_with_timeout(Duration::from_millis(80), || Err(TryLockError::WouldBlock)).unwrap_err();
    assert_eq!(timed_out.kind(), io::ErrorKind::TimedOut);

    let real_err = io::Error::from(io::ErrorKind::PermissionDenied);
    assert!(!is_unsupported_lock_error(&real_err));
    let failed = lock_with_timeout(Duration::from_millis(50), || {
        Err(TryLockError::Error(io::Error::from(io::ErrorKind::PermissionDenied)))
    })
    .unwrap_err();
    assert_eq!(failed.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn sync_dir_and_sync_file_ignore_unsupported_errors_and_fail_on_real_io() {
    let root = crate::shared::test_dir("appimage-stage-sync");
    fs::create_dir_all(&root).unwrap();
    let sample = root.join("sample.txt");
    fs::write(&sample, b"hello").unwrap();

    // Real directory and real regular file succeed.
    sync_dir(&root).unwrap();
    let sample_file = OpenOptions::new().read(true).write(true).open(&sample).unwrap();
    sync_file(&sample_file).unwrap();

    #[cfg(unix)]
    {
        let missing = sync_dir(&root.join("does-not-exist")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        // On Linux, where AppImages run, fsyncing /dev/null returns EINVAL: both sync_dir and sync_file ignore it.
        if cfg!(target_os = "linux") {
            sync_dir(Path::new("/dev/null")).unwrap();
            sync_file(&File::open("/dev/null").unwrap()).unwrap();
        }

        for code in [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS, libc::EBADF, libc::EROFS] {
            sync_dir_with(|| Err(io::Error::from_raw_os_error(code))).unwrap();
        }
        for code in [libc::EIO, libc::ENOSPC] {
            assert_eq!(
                sync_dir_with(|| Err(io::Error::from_raw_os_error(code))).unwrap_err().raw_os_error(),
                Some(code)
            );
        }

        // File fsync ignores EINVAL/EOPNOTSUPP/ENOSYS, but fails on EBADF/EROFS/EIO/ENOSPC.
        for code in [libc::EINVAL, libc::EOPNOTSUPP, libc::ENOSYS] {
            sync_file_with(|| Err(io::Error::from_raw_os_error(code))).unwrap();
        }
        for code in [libc::EBADF, libc::EROFS, libc::EIO, libc::ENOSPC] {
            assert_eq!(
                sync_file_with(|| Err(io::Error::from_raw_os_error(code))).unwrap_err().raw_os_error(),
                Some(code)
            );
        }
        // On Linux, an O_PATH file descriptor genuinely returns EBADF from sync_file(&file) in the kernel.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let opath = OpenOptions::new().read(true).custom_flags(libc::O_PATH).open(&sample).unwrap();
            assert_eq!(sync_file(&opath).unwrap_err().raw_os_error(), Some(libc::EBADF));
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn guard_modes_handle_contention_timeouts_staged_copies_and_legacy_bin_cleanup() {
    let root = crate::shared::test_dir("appimage-stage-best-effort");
    let appdir = root.join("appdir");
    let app_exe = create_fake_bundle(&appdir.join("usr").join("bin"), b"app", "<html>a</html>", "export default 1;");
    let pkg_exe = root.join("usr").join("bin").join(SERVER_BIN_NAME);
    fs::create_dir_all(pkg_exe.parent().unwrap()).unwrap();
    fs::write(&pkg_exe, b"pkg").unwrap();

    // Stage a version first so we have a real staged_exe (no APPDIR).
    let xdg = root.join("xdg");
    let held = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    let staged_exe = stage_payload_locked_with(&app_exe, &held.versions_dir, true, |_| false).unwrap();

    // Hold the staging lock and pass full LOCK_TIMEOUT (45s):
    // 1. Package-install enable & disable cap wait to ~1s and return Ok(None).
    let started = Instant::now();
    assert!(
        acquire_guard_for(&pkg_exe, None, Some(xdg.as_os_str()), None, GuardMode::Enable, LOCK_TIMEOUT)
            .unwrap()
            .is_none()
    );
    assert!(started.elapsed() < Duration::from_secs(4), "non-staging wait must be capped near 1s");

    let short = Duration::from_millis(80);
    assert!(
        acquire_guard_for(&pkg_exe, None, Some(xdg.as_os_str()), None, GuardMode::Disable, short).unwrap().is_none()
    );
    assert!(
        acquire_guard_for(&app_exe, Some(appdir.as_os_str()), Some(xdg.as_os_str()), None, GuardMode::Disable, short)
            .unwrap()
            .is_none()
    );
    assert!(
        acquire_guard_for(&staged_exe, None, Some(xdg.as_os_str()), None, GuardMode::Disable, short).unwrap().is_none()
    );

    // 2. Opportunistic (refresh / read migration): contended lock returns TimedOut for EVERY install kind
    //    (AppImage, staged copy without APPDIR, and package install) and is capped near 3s.
    let opp_start = Instant::now();
    let err = acquire_guard_for(&staged_exe, None, Some(xdg.as_os_str()), None, GuardMode::Opportunistic, LOCK_TIMEOUT)
        .err()
        .unwrap();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(opp_start.elapsed() < Duration::from_secs(6), "opportunistic wait must stay well under 30s");

    assert_eq!(
        acquire_guard_for(&pkg_exe, None, Some(xdg.as_os_str()), None, GuardMode::Opportunistic, short)
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(
        acquire_guard_for(
            &app_exe,
            Some(appdir.as_os_str()),
            Some(xdg.as_os_str()),
            None,
            GuardMode::Opportunistic,
            short
        )
        .err()
        .unwrap()
        .kind(),
        io::ErrorKind::TimedOut
    );

    // 3. Explicit enable from an AppImage or a staged copy requires the lock and returns TimedOut.
    assert_eq!(
        acquire_guard_for(&app_exe, Some(appdir.as_os_str()), Some(xdg.as_os_str()), None, GuardMode::Enable, short)
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::TimedOut
    );
    assert_eq!(
        acquire_guard_for(&staged_exe, None, Some(xdg.as_os_str()), None, GuardMode::Enable, short)
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::TimedOut
    );

    drop(held);

    // 4. cleanup_legacy_bin_only:
    //    (a) pure package install removes unused legacy CodeNomad/bin/codenomad-rs without creating CodeNomad/server.
    let legacy_xdg = root.join("legacy-only-xdg");
    let legacy_bin = legacy_xdg.join("CodeNomad").join("bin").join(SERVER_BIN_NAME);
    fs::create_dir_all(legacy_bin.parent().unwrap()).unwrap();
    fs::write(&legacy_bin, b"old").unwrap();
    //    (b) unit referencing legacy_bin keeps it intact.
    let unit_file = root.join("legacy-ref.service");
    write_owned_unit(&unit_file, &legacy_bin);
    cleanup_legacy_bin_only(Some(legacy_xdg.as_os_str()), None, Some(&unit_file), Some(&pkg_exe));
    assert!(legacy_bin.is_file(), "unit-referenced legacy binary must be preserved");
    assert!(!legacy_xdg.join("CodeNomad").join("server").exists());
    //    (c) once unit points elsewhere, legacy_bin is removed without creating CodeNomad/server.
    write_owned_unit(&unit_file, &pkg_exe);
    cleanup_legacy_bin_only(Some(legacy_xdg.as_os_str()), None, Some(&unit_file), Some(&pkg_exe));
    assert!(!legacy_bin.exists());
    assert!(!legacy_xdg.join("CodeNomad").join("server").exists());
    //    (d) when CodeNomad/server already exists, cleanup_legacy_bin_only does nothing.
    fs::create_dir_all(legacy_xdg.join("CodeNomad").join("server")).unwrap();
    fs::create_dir_all(legacy_bin.parent().unwrap()).unwrap();
    fs::write(&legacy_bin, b"old-with-server-dir").unwrap();
    cleanup_legacy_bin_only(Some(legacy_xdg.as_os_str()), None, Some(&unit_file), Some(&pkg_exe));
    assert!(legacy_bin.is_file(), "cleanup_legacy_bin_only must skip when CodeNomad/server exists");

    // 5. On Unix, verify an existing folder or symlink target keeps its mode untouched, and a
    //    read-only (0500) leftover CodeNomad/server dir stays best-effort for non-AppImage installs.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let existing_xdg = root.join("existing-mode-xdg");
        let existing_server = existing_xdg.join("CodeNomad").join("server");
        fs::create_dir_all(&existing_server).unwrap();
        fs::set_permissions(&existing_server, fs::Permissions::from_mode(0o755)).unwrap();
        let guard = StageGuard::acquire(Some(existing_xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
        assert_eq!(mode(&existing_server), 0o755, "existing folder mode must never be changed");
        assert_eq!(mode(&guard.versions_dir), 0o700, "newly created versions folder gets 0700");
        drop(guard);

        let linked_xdg = root.join("linked-mode-xdg");
        let target_dir = root.join("linked-mode-target");
        fs::create_dir_all(&target_dir).unwrap();
        fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(linked_xdg.join("CodeNomad")).unwrap();
        symlink(&target_dir, linked_xdg.join("CodeNomad").join("server")).unwrap();
        let guard = StageGuard::acquire(Some(linked_xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
        assert_eq!(mode(&target_dir), 0o755, "symlink target mode must never be changed");
        drop(guard);

        let ro_xdg = root.join("ro-xdg");
        let ro_server = ro_xdg.join("CodeNomad").join("server");
        fs::create_dir_all(&ro_server).unwrap();
        fs::set_permissions(&ro_server, fs::Permissions::from_mode(0o500)).unwrap();
        for mode_kind in [GuardMode::Enable, GuardMode::Disable, GuardMode::Opportunistic] {
            assert!(
                acquire_guard_for(&pkg_exe, None, Some(ro_xdg.as_os_str()), None, mode_kind, short).unwrap().is_none()
            );
        }
        assert!(
            acquire_guard_for(
                &app_exe,
                Some(appdir.as_os_str()),
                Some(ro_xdg.as_os_str()),
                None,
                GuardMode::Disable,
                short
            )
            .unwrap()
            .is_none()
        );
        assert!(
            acquire_guard_for(
                &app_exe,
                Some(appdir.as_os_str()),
                Some(ro_xdg.as_os_str()),
                None,
                GuardMode::Enable,
                short
            )
            .is_err()
        );
        assert_eq!(mode(&ro_server), 0o500);
        let _ = fs::set_permissions(&ro_server, fs::Permissions::from_mode(0o700));
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn publish_reuses_complete_target_and_drops_temp_dir_when_rename_races() {
    let root = crate::shared::test_dir("appimage-stage-rename-race");
    let src = root.join("app");
    let xdg = root.join("xdg");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");
    let payload = PayloadManifest::inspect(&exe).unwrap();

    let guard = StageGuard::acquire(Some(xdg.as_os_str()), None, LOCK_TIMEOUT).unwrap();
    // Pre-populate target_dir as a complete copy of the same version (as if another process won the rename).
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, true, |_| false).unwrap();
    let target_dir = staged.parent().unwrap();
    let tmp_dir = guard.versions_dir.join(".tmp-racing-peer");
    populate_temp_dir(&tmp_dir, &payload).unwrap();

    // Final rename into existing complete target fails at OS level -> drops tmp_dir and succeeds using target.
    publish_staged_dir(&tmp_dir, target_dir, &guard.versions_dir, &payload.fingerprint, None, &|_| false).unwrap();
    assert!(!tmp_dir.exists(), "temporary folder must be removed");
    assert!(is_complete_staged_payload(target_dir, &payload.fingerprint));

    drop(guard);
    let _ = fs::remove_dir_all(&root);
}
