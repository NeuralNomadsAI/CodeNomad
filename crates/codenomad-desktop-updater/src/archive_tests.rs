use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use flate2::{Compression, write::GzEncoder};

use super::{
    alpha_tests::temp_dir, extract_macos_app_bundle, is_alpha_label, macos_app_bundle_from_exe,
    replace_file_atomically, swap_directory_atomically, validate_linux_appimage_target,
};

fn write_tar_entry(out: &mut Vec<u8>, name: &str, typeflag: u8, linkname: &str, payload: &[u8]) {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    header[100..107].copy_from_slice(if typeflag == b'5' {
        b"0000755"
    } else {
        b"0000644"
    });
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    let size_octal = format!("{:011o}", payload.len());
    header[124..135].copy_from_slice(size_octal.as_bytes());
    header[136..147].copy_from_slice(b"00000000000");
    header[148..156].fill(b' ');
    header[156] = typeflag;
    let link_bytes = linkname.as_bytes();
    header[157..157 + link_bytes.len()].copy_from_slice(link_bytes);
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let checksum: u32 = header.iter().map(|&b| b as u32).sum();
    let chk = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(chk.as_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    let rem = payload.len() % 512;
    if rem != 0 {
        out.resize(out.len() + (512 - rem), 0);
    }
}

fn build_tar_gz(path: &Path, entries: &[(&str, u8, &str, &[u8])]) {
    let mut raw = Vec::new();
    for &(name, kind, link, payload) in entries {
        write_tar_entry(&mut raw, name, kind, link, payload);
    }
    raw.extend_from_slice(&[0u8; 1024]);
    let file = fs::File::create(path).expect("create tar.gz");
    let mut gz = GzEncoder::new(file, Compression::default());
    gz.write_all(&raw).expect("write gz");
    gz.finish().expect("finish gz");
}

#[test]
fn macos_bundle_extraction_and_atomic_swap_validate_paths_and_reject_escapes() {
    assert_eq!(
        macos_app_bundle_from_exe(Path::new(
            "/Applications/CodeNomad Rune.app/Contents/MacOS/codenomad-rune"
        )),
        Some(PathBuf::from("/Applications/CodeNomad Rune.app"))
    );
    assert_eq!(
        macos_app_bundle_from_exe(Path::new("/usr/local/bin/codenomad-rune")),
        None
    );

    let root = temp_dir("macos-archive");
    let valid_tar = root.join("valid.app.tar.gz");
    build_tar_gz(
        &valid_tar,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/MacOS/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/MacOS/codenomad-rune",
                b'0',
                "",
                b"new-binary-v2",
            ),
        ],
    );
    let extract_dir = root.join("extracted");
    let app_path = extract_macos_app_bundle(&valid_tar, &extract_dir, 1024 * 1024)
        .expect("valid .app.tar.gz must extract");
    assert_eq!(
        fs::read(app_path.join("Contents/MacOS/codenomad-rune")).unwrap(),
        b"new-binary-v2"
    );

    // Atomic swap replaces an existing bundle cleanly.
    let target_app = root.join("CodeNomad Rune.app");
    fs::create_dir_all(target_app.join("Contents/MacOS")).unwrap();
    fs::write(
        target_app.join("Contents/MacOS/codenomad-rune"),
        b"old-binary-v1",
    )
    .unwrap();
    swap_directory_atomically(&app_path, &target_app).expect("atomic swap");
    assert_eq!(
        fs::read(target_app.join("Contents/MacOS/codenomad-rune")).unwrap(),
        b"new-binary-v2"
    );

    // Reject path traversal (`..`).
    let bad_traversal = root.join("traversal.app.tar.gz");
    build_tar_gz(
        &bad_traversal,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/../escape.txt", b'0', "", b"evil"),
        ],
    );
    let bad_dir = root.join("bad-traversal");
    assert!(extract_macos_app_bundle(&bad_traversal, &bad_dir, 1024 * 1024).is_err());
    assert!(!bad_dir.exists(), "failed extraction must clean up");

    // Reject escaping symlink.
    let bad_symlink = root.join("symlink.app.tar.gz");
    build_tar_gz(
        &bad_symlink,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/escape",
                b'2',
                "../../outside",
                b"",
            ),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_symlink, &root.join("bad-sym"), 1024 * 1024).is_err());

    // Reject multiple top-level entries.
    let bad_multi = root.join("multi.app.tar.gz");
    build_tar_gz(
        &bad_multi,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("Other.app/", b'5', "", b""),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_multi, &root.join("bad-multi"), 1024 * 1024).is_err());

    // Reject hardlinks.
    let bad_hardlink = root.join("hardlink.app.tar.gz");
    build_tar_gz(
        &bad_hardlink,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            (
                "CodeNomad Rune.app/Contents/link",
                b'1',
                "CodeNomad Rune.app/Contents/orig",
                b"",
            ),
        ],
    );
    assert!(extract_macos_app_bundle(&bad_hardlink, &root.join("bad-hl"), 1024 * 1024).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn macos_install_requires_plist_and_both_executables() {
    use super::stage::validate_macos_install_bundle as validate;

    let root = temp_dir("macos-install");
    let contents = root.join("Contents");
    let binaries = contents.join("MacOS");
    fs::create_dir_all(&binaries).unwrap();
    assert!(validate(&root).is_err());
    let plist = contents.join("Info.plist");
    fs::write(&plist, b"<plist/>").unwrap();
    for name in ["codenomad-rune", "codenomad-rs"] {
        assert!(validate(&root).is_err());
        let exe = binaries.join(name);
        fs::write(&exe, b"binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(validate(&root).is_err());
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    validate(&root).unwrap();
    fs::write(&plist, b"").unwrap();
    assert!(validate(&root).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn linux_appimage_validation_and_atomic_replacement_work() {
    let root = temp_dir("linux-appimage");
    let target = root.join("CodeNomad-Rune.AppImage");
    let staged = root.join("staged.AppImage");
    fs::write(&target, b"old-appimage").unwrap();
    fs::write(&staged, b"new-appimage-v2").unwrap();

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(validate_linux_appimage_target(&target).is_err());
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(validate_linux_appimage_target(&target).unwrap(), target);
    assert!(validate_linux_appimage_target(Path::new("relative.AppImage")).is_err());
    assert!(validate_linux_appimage_target(&root).is_err());
    assert!(validate_linux_appimage_target(&root.join("missing.AppImage")).is_err());

    let mount = root.join("mount");
    fs::create_dir(&mount).unwrap();
    let exe = mount.join("codenomad-rune");
    fs::write(&exe, b"app").unwrap();
    assert_eq!(
        super::stage::mounted_appimage(&exe, &mount, &target),
        Some(target.clone())
    );
    assert!(super::stage::mounted_appimage(&staged, &mount, &target).is_none());

    replace_file_atomically(&staged, &target).expect("atomic file replace");
    assert_eq!(fs::read(&target).unwrap(), b"new-appimage-v2");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn macos_archive_extraction_ignores_binary_pax_xattrs_and_rejects_exact_alpha_boundaries() {
    assert!(is_alpha_label("1.2.0-alpha"));
    assert!(is_alpha_label("1.2.0-alpha+build.1"));
    assert!(is_alpha_label("1.2.0-alpha-20261129-abcdef12"));
    assert!(is_alpha_label("1.2.0-alpha.1"));
    assert!(!is_alpha_label("1.2.0-alphabet"));
    assert!(!is_alpha_label("1.2.0-dev-20261129-abcdef12"));

    // Build a .app.tar.gz containing a PAX extended header (`typeflag = 'x'`) with a binary
    // `SCHILY.xattr.com.apple.provenance` value containing invalid UTF-8 bytes, as emitted by
    // macOS bsdtar when xattrs are present.
    let root = temp_dir("macos-pax-binary");
    let archive = root.join("binary-xattr.app.tar.gz");
    let mut pax_record = Vec::new();
    let mut body = b"SCHILY.xattr.com.apple.provenance=".to_vec();
    body.extend_from_slice(&[0x01, 0x02, 0xFF, 0xFE, 0x80, b'\n']);
    // Length prefix includes itself + space + body.
    let mut total_len = body.len() + 3;
    loop {
        let prefix = format!("{total_len} ");
        let candidate = prefix.len() + body.len();
        if candidate == total_len {
            pax_record.extend_from_slice(prefix.as_bytes());
            pax_record.extend_from_slice(&body);
            break;
        }
        total_len = candidate;
    }

    build_tar_gz(
        &archive,
        &[
            ("CodeNomad Rune.app/", b'5', "", b""),
            ("CodeNomad Rune.app/Contents/", b'5', "", b""),
            ("PaxHeader/Info.plist", b'x', "", &pax_record),
            (
                "CodeNomad Rune.app/Contents/Info.plist",
                b'0',
                "",
                b"<plist/>",
            ),
        ],
    );

    let extracted = extract_macos_app_bundle(&archive, &root.join("out"), 1024 * 1024)
        .expect("binary macOS SCHILY.xattr PAX record must be ignored without UTF-8 error");
    assert_eq!(
        fs::read(extracted.join("Contents/Info.plist")).unwrap(),
        b"<plist/>"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn macos_updater_bridge_accepts_renamed_binary_and_migrates_bundle_name() {
    let root = temp_dir("macos-rename-bridge");
    let current = root.join("CodeNomad Rune.app");
    fs::create_dir_all(current.join("Contents/MacOS")).unwrap();
    fs::write(current.join("Contents/Info.plist"), b"old-plist").unwrap();
    fs::write(current.join("Contents/MacOS/codenomad-rune"), b"old").unwrap();

    let staged = root.join("staged/CodeNomad.app");
    fs::create_dir_all(staged.join("Contents/MacOS")).unwrap();
    fs::write(staged.join("Contents/Info.plist"), b"new-plist").unwrap();
    fs::write(staged.join("Contents/MacOS/codenomad"), b"new-app").unwrap();
    fs::write(staged.join("Contents/MacOS/codenomad-rs"), b"new-srv").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for bin in ["Contents/MacOS/codenomad", "Contents/MacOS/codenomad-rs"] {
            fs::set_permissions(staged.join(bin), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    super::stage::validate_macos_install_bundle(&staged)
        .expect("renamed Contents/MacOS/codenomad bundle must validate");

    let target = root.join("CodeNomad.app");
    let activated = super::archive::swap_or_rename_directory_atomically(&staged, &current, &target)
        .expect("rename swap succeeds when CodeNomad.app is free");
    assert_eq!(activated, target);
    assert!(!current.exists());
    assert_eq!(
        fs::read(target.join("Contents/MacOS/codenomad")).unwrap(),
        b"new-app"
    );

    // When CodeNomad.app already exists, keep replacing current in place without clobbering it.
    let current2 = root.join("CodeNomad Rune.app");
    fs::create_dir_all(current2.join("Contents/MacOS")).unwrap();
    fs::write(current2.join("Contents/MacOS/codenomad-rune"), b"old2").unwrap();
    let staged2 = root.join("staged2/CodeNomad.app");
    fs::create_dir_all(staged2.join("Contents/MacOS")).unwrap();
    fs::write(staged2.join("Contents/MacOS/codenomad"), b"new2").unwrap();
    let activated2 =
        super::archive::swap_or_rename_directory_atomically(&staged2, &current2, &target)
            .expect("falls back to in-place swap when target already exists");
    assert_eq!(activated2, current2);
    assert_eq!(
        fs::read(current2.join("Contents/MacOS/codenomad")).unwrap(),
        b"new2"
    );
    assert_eq!(
        fs::read(target.join("Contents/MacOS/codenomad")).unwrap(),
        b"new-app"
    );
}
