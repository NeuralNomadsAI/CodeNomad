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

#[test]
fn appimage_detection_matches_env_appdir_and_temporary_mounts() {
    assert!(is_appimage_exe(Path::new("/usr/bin/codenomad-rs"), Some(OsStr::new("/home/u/CodeNomad.AppImage")), None,));
    assert!(is_appimage_exe(Path::new("/tmp/.mount_CodeNomad123/usr/bin/codenomad-rs"), None, None));
    assert!(is_appimage_exe(Path::new("/tmp/appimage_extracted_0123456789abcdef/usr/bin/codenomad-rs"), None, None,));
    assert!(is_appimage_exe(Path::new("/opt/mount/usr/bin/codenomad-rs"), None, Some(OsStr::new("/opt/mount")),));
    assert!(!is_appimage_exe(Path::new("/usr/bin/codenomad-rs"), None, None));
}

#[test]
fn stages_complete_payload_with_private_permissions_and_home_fallback() {
    let root = crate::shared::test_dir("appimage-stage-complete");
    let src = root.join("appdir").join("usr").join("bin");
    let xdg = root.join("xdg-data");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    let staged = stage_payload_with(&exe, Some(xdg.as_os_str()), None, |_| false).unwrap();
    let version_dir = staged.parent().unwrap();
    assert!(version_dir.starts_with(xdg.join("CodeNomad").join("server").join("versions")));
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
        assert_eq!(mode(&xdg.join("CodeNomad").join("server")), 0o700);
        assert_eq!(mode(&xdg.join("CodeNomad").join("server").join("versions")), 0o700);
        assert_eq!(mode(version_dir), 0o700);
        assert_eq!(mode(&version_dir.join("public")), 0o700);
        assert_eq!(mode(&version_dir.join("plugins")), 0o700);
        assert_eq!(mode(&staged), 0o700);
        assert_eq!(mode(&version_dir.join("public").join("index.html")), 0o600);
        assert_eq!(mode(&version_dir.join("plugins").join("codenomad").join("plugin.mjs")), 0o600);
    }

    // Relative XDG_DATA_HOME falls back to HOME/.local/share.
    let home = root.join("home");
    let staged_home =
        stage_payload_with(&exe, Some(OsStr::new("relative/xdg")), Some(home.as_os_str()), |_| false).unwrap();
    assert!(
        staged_home.starts_with(home.join(".local").join("share").join("CodeNomad").join("server").join("versions"))
    );

    // Missing public/ or plugins/ is refused rather than staging a broken binary.
    let incomplete_src = root.join("incomplete");
    fs::create_dir_all(&incomplete_src).unwrap();
    let bare_exe = incomplete_src.join(SERVER_BIN_NAME);
    fs::write(&bare_exe, b"bare").unwrap();
    assert!(stage_payload_with(&bare_exe, Some(xdg.as_os_str()), None, |_| false).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn staging_same_version_is_a_noop_and_new_version_preserves_in_use_old_version() {
    let root = crate::shared::test_dir("appimage-stage-noop-and-upgrade");
    let src1 = root.join("app1");
    let src2 = root.join("app2");
    let xdg = root.join("xdg");
    let exe1 = create_fake_bundle(&src1, b"server-v1", "<html>v1</html>", "export default 1;");
    let exe2 = create_fake_bundle(&src2, b"server-v2", "<html>v2</html>", "export default 2;");

    let staged1 = stage_payload_with(&exe1, Some(xdg.as_os_str()), None, |_| false).unwrap();
    let v1_dir = staged1.parent().unwrap().to_path_buf();
    let sentinel = v1_dir.join("public").join("noop-sentinel");
    fs::write(&sentinel, b"untouched").unwrap();

    // Re-staging identical payload reuses the existing version directory without rewriting it.
    let staged1_again = stage_payload_with(&exe1, Some(xdg.as_os_str()), None, |_| false).unwrap();
    assert_eq!(staged1_again, staged1);
    assert!(sentinel.is_file());

    // Staging v2 creates a separate version directory while v1 stays intact.
    let staged2 = stage_payload_with(&exe2, Some(xdg.as_os_str()), None, |_| false).unwrap();
    let v2_dir = staged2.parent().unwrap().to_path_buf();
    assert_ne!(v1_dir, v2_dir);
    assert_eq!(fs::read(&staged1).unwrap(), b"server-v1");
    assert_eq!(fs::read(&staged2).unwrap(), b"server-v2");

    // While v1 is reported in use, cleanup keeps v1 intact.
    cleanup_unused_with(Some(&staged2), Some(xdg.as_os_str()), None, |p| p == v1_dir).unwrap();
    assert!(v1_dir.is_dir());
    assert!(v2_dir.is_dir());

    // Once v1 is no longer in use, cleanup removes v1 and keeps v2.
    cleanup_unused_with(Some(&staged2), Some(xdg.as_os_str()), None, |_| false).unwrap();
    assert!(!v1_dir.exists());
    assert!(v2_dir.is_dir());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn incomplete_target_directory_is_replaced_atomically_unless_in_use() {
    let root = crate::shared::test_dir("appimage-stage-replace-incomplete");
    let src = root.join("app");
    let xdg = root.join("xdg");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    let staged = stage_payload_with(&exe, Some(xdg.as_os_str()), None, |_| false).unwrap();
    let version_dir = staged.parent().unwrap().to_path_buf();

    // Corrupt the staged version by removing index.html.
    fs::remove_file(version_dir.join("public").join("index.html")).unwrap();

    // If still in use, refuse to replace files out from under a running server.
    assert!(stage_payload_with(&exe, Some(xdg.as_os_str()), None, |p| p == version_dir).is_err());

    // Once idle, re-staging atomically replaces the incomplete directory with a complete one.
    let repaired = stage_payload_with(&exe, Some(xdg.as_os_str()), None, |_| false).unwrap();
    assert_eq!(repaired, staged);
    assert_eq!(fs::read_to_string(version_dir.join("public").join("index.html")).unwrap(), "<html>v1</html>");

    // No temporary or broken sibling directories remain.
    let versions_dir = version_dir.parent().unwrap();
    let leftovers: Vec<_> =
        fs::read_dir(versions_dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(leftovers.len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn concurrent_staging_produces_one_complete_version_without_corruption() {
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
            stage_payload_with(&exe, Some(xdg.as_os_str()), None, |_| false).unwrap()
        }));
    }
    let results: HashSet<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.len(), 1);
    let staged = results.into_iter().next().unwrap();
    let version_dir = staged.parent().unwrap();
    assert_eq!(fs::read(&staged).unwrap().len(), 128 * 1024);
    assert_eq!(fs::read_to_string(version_dir.join("public").join("index.html")).unwrap(), "<html>ok</html>");
    assert_eq!(
        fs::read_to_string(version_dir.join("plugins").join("codenomad").join("plugin.mjs")).unwrap(),
        "export default 'ok';"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_symlinked_and_non_directory_targets() {
    let root = crate::shared::test_dir("appimage-stage-symlinks");
    let src = root.join("app");
    let exe = create_fake_bundle(&src, b"server-v1", "<html>v1</html>", "export default 1;");

    // Blocked by a regular file where `server` directory belongs.
    let blocked_file = root.join("xdg-file");
    fs::create_dir_all(blocked_file.join("CodeNomad")).unwrap();
    fs::write(blocked_file.join("CodeNomad").join("server"), b"not-a-dir").unwrap();
    assert!(stage_payload_with(&exe, Some(blocked_file.as_os_str()), None, |_| false).is_err());

    // Blocked by a regular file at the versioned target directory path.
    let payload = SourcePayload::inspect(&exe).unwrap();
    let blocked_version = root.join("xdg-version-file");
    let versions_dir = blocked_version.join("CodeNomad").join("server").join("versions");
    fs::create_dir_all(&versions_dir).unwrap();
    fs::write(versions_dir.join(&payload.version_key), b"not-a-dir").unwrap();
    assert!(stage_payload_with(&exe, Some(blocked_version.as_os_str()), None, |_| false).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let decoy = root.join("decoy");
        fs::create_dir_all(&decoy).unwrap();

        // Symlinked `CodeNomad/server` directory is refused.
        let sym_server = root.join("xdg-sym-server");
        fs::create_dir_all(sym_server.join("CodeNomad")).unwrap();
        symlink(&decoy, sym_server.join("CodeNomad").join("server")).unwrap();
        assert!(stage_payload_with(&exe, Some(sym_server.as_os_str()), None, |_| false).is_err());

        // Symlinked `versions/<key>` target is refused.
        let sym_version = root.join("xdg-sym-version");
        let v_dir = sym_version.join("CodeNomad").join("server").join("versions");
        fs::create_dir_all(&v_dir).unwrap();
        symlink(&decoy, v_dir.join(&payload.version_key)).unwrap();
        assert!(stage_payload_with(&exe, Some(sym_version.as_os_str()), None, |_| false).is_err());

        // Symlinked `.stage.lock` is refused.
        let sym_lock = root.join("xdg-sym-lock");
        let s_dir = sym_lock.join("CodeNomad").join("server");
        fs::create_dir_all(&s_dir).unwrap();
        let decoy_file = root.join("decoy-lock");
        fs::write(&decoy_file, b"").unwrap();
        symlink(&decoy_file, s_dir.join(STAGE_LOCK)).unwrap();
        assert!(stage_payload_with(&exe, Some(sym_lock.as_os_str()), None, |_| false).is_err());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn migration_cleans_legacy_bin_entry_only_when_unused() {
    let root = crate::shared::test_dir("appimage-stage-legacy-migration");
    let src = root.join("app");
    let xdg = root.join("xdg");
    let exe = create_fake_bundle(&src, b"server-v2", "<html>v2</html>", "export default 2;");

    let legacy_dir = xdg.join("CodeNomad").join("bin");
    let legacy_bin = legacy_dir.join(SERVER_BIN_NAME);
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(&legacy_bin, b"old-single-binary").unwrap();

    let staged = stage_payload_with(&exe, Some(xdg.as_os_str()), None, |_| false).unwrap();

    // While the legacy binary is still running, cleanup preserves it.
    cleanup_unused_with(Some(&staged), Some(xdg.as_os_str()), None, |p| p == legacy_bin).unwrap();
    assert!(legacy_bin.is_file());

    // Once the legacy binary exits, cleanup removes it and the now-empty bin directory.
    cleanup_unused_with(Some(&staged), Some(xdg.as_os_str()), None, |_| false).unwrap();
    assert!(!legacy_bin.exists());
    assert!(!legacy_dir.exists());
    assert!(staged.is_file());

    let _ = fs::remove_dir_all(&root);
}
