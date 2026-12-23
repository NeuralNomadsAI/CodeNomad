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
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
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
    let staged_home = stage_payload_locked_with(&exe, &guard_home.versions_dir, |_| false).unwrap();
    let expected_root = dunce::canonicalize(home.join(".local").join("share")).unwrap();
    assert!(staged_home.starts_with(expected_root.join("CodeNomad").join("server").join("versions")));

    // Missing public/ or plugins/ is refused rather than staging a broken binary.
    let incomplete_src = root.join("incomplete");
    fs::create_dir_all(&incomplete_src).unwrap();
    let bare_exe = incomplete_src.join(SERVER_BIN_NAME);
    fs::write(&bare_exe, b"bare").unwrap();
    assert!(stage_payload_locked_with(&bare_exe, &guard.versions_dir, |_| false).is_err());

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
    let staged = stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
    let version_dir = staged.parent().unwrap().to_path_buf();

    // Leftover .tmp-* / .broken-* entries are cleaned right before staging.
    let stale_tmp = guard.versions_dir.join(".tmp-leftover");
    let stale_broken = guard.versions_dir.join(".broken-leftover");
    fs::create_dir_all(&stale_tmp).unwrap();
    fs::create_dir_all(&stale_broken).unwrap();

    // 1. Corrupt the staged binary -> refused while in use, repaired once idle.
    fs::write(&staged, b"corrupt").unwrap();
    assert!(stage_payload_locked_with(&exe, &guard.versions_dir, |p| p == version_dir).is_err());
    assert!(!stale_tmp.exists() && !stale_broken.exists());
    let repaired = stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
    assert_eq!(repaired, staged);
    assert_eq!(fs::read(&staged).unwrap(), b"server-v1");

    // 2. Truncate an arbitrary nested public/ file -> repaired.
    let nested_public = version_dir.join("public").join("snippets").join("mod").join("inline.js");
    fs::write(&nested_public, b"").unwrap();
    stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
    assert_eq!(fs::read_to_string(&nested_public).unwrap(), "export {}");

    // 3. Corrupt a plugins/ file -> repaired.
    let plugin = version_dir.join("plugins").join("codenomad").join("plugin.mjs");
    fs::write(&plugin, b"truncated").unwrap();
    stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "export default 1;");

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
    let staged1 = stage_payload_locked_with(&exe1, &guard.versions_dir, |_| false).unwrap();
    let staged2 = stage_payload_locked_with(&exe2, &guard.versions_dir, |_| false).unwrap();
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
    let staged1_again = stage_payload_locked_with(&exe1, &guard.versions_dir, |_| false).unwrap();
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

    drop(guard);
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
            stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap()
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
fn refuses_symlinked_targets_and_canonicalizes_symlinked_home() {
    let root = crate::shared::test_dir("appimage-stage-symlinks");
    let src = root.join("app");
    #[cfg_attr(not(unix), allow(unused_variables))]
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    // Regular file at CodeNomad/server is refused.
    let blocked_file = root.join("xdg-file");
    fs::create_dir_all(blocked_file.join("CodeNomad")).unwrap();
    fs::write(blocked_file.join("CodeNomad").join("server"), b"not-a-dir").unwrap();
    assert!(StageGuard::acquire(Some(blocked_file.as_os_str()), None, LOCK_TIMEOUT).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let decoy = root.join("decoy");
        fs::create_dir_all(&decoy).unwrap();

        // Symlinked HOME (e.g. /home -> /var/home) canonicalizes cleanly while staging succeeds.
        let real_home = root.join("var-home").join("u");
        let link_home = root.join("home-link");
        fs::create_dir_all(&real_home).unwrap();
        symlink(&real_home, &link_home).unwrap();
        let guard = StageGuard::acquire(None, Some(link_home.as_os_str()), LOCK_TIMEOUT).unwrap();
        let staged = stage_payload_locked_with(&exe, &guard.versions_dir, |_| false).unwrap();
        let canonical_real_home = dunce::canonicalize(&real_home).unwrap();
        assert!(staged.starts_with(&canonical_real_home));
        assert!(is_staged_exe(&staged, None, Some(link_home.as_os_str())));
        assert!(proc_exe_matches_target(&staged, staged.parent().unwrap()));
        drop(guard);

        // Symlinked CodeNomad/server directory is refused.
        let sym_server = root.join("xdg-sym-server");
        fs::create_dir_all(sym_server.join("CodeNomad")).unwrap();
        symlink(&decoy, sym_server.join("CodeNomad").join("server")).unwrap();
        assert!(StageGuard::acquire(Some(sym_server.as_os_str()), None, LOCK_TIMEOUT).is_err());

        // Symlinked versions/<key> target is refused.
        let payload = PayloadManifest::inspect(&exe).unwrap();
        let sym_version = root.join("xdg-sym-version");
        let guard_v = StageGuard::acquire(Some(sym_version.as_os_str()), None, LOCK_TIMEOUT).unwrap();
        symlink(&decoy, guard_v.versions_dir.join(&payload.version_key)).unwrap();
        assert!(stage_payload_locked_with(&exe, &guard_v.versions_dir, |_| false).is_err());
        drop(guard_v);

        // Symlinked .stage.lock is refused.
        let sym_lock = root.join("xdg-sym-lock");
        let s_dir = sym_lock.join("CodeNomad").join("server");
        fs::create_dir_all(&s_dir).unwrap();
        let decoy_file = root.join("decoy-lock");
        fs::write(&decoy_file, b"").unwrap();
        symlink(&decoy_file, s_dir.join(STAGE_LOCK)).unwrap();
        assert!(StageGuard::acquire(Some(sym_lock.as_os_str()), None, LOCK_TIMEOUT).is_err());
    }

    let _ = fs::remove_dir_all(&root);
}
