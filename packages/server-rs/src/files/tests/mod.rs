#[cfg(any(windows, target_os = "macos"))]
use super::relative;
use super::workspace_path;
use std::path::Path;

mod list;
mod write;

#[test]
#[cfg(windows)]
fn rejects_unrepresentable_or_protected_project_paths() {
    for p in [
        "../x",
        "sub/../x",
        "\\\\host\\share\\x",
        "C:relative",
        "NUL.txt",
        "lpt²",
        "file:stream",
        ".GiT/config",
        "x.",
        "x/",
    ] {
        assert!(relative(p, false).is_err(), "{p}");
    }
    assert_eq!(relative("dossier\\étude.txt", false).unwrap(), "dossier/étude.txt");
}

#[test]
#[cfg(any(windows, target_os = "macos"))]
fn git_directory_is_protected_in_any_case() {
    for p in [".GIT/config", "sub/.Git/HEAD"] {
        assert!(relative(p, false).is_err(), "{p}");
    }
}

#[test]
#[cfg(windows)]
fn absolute_paths_are_admitted_lexically() {
    let root = Path::new(r"C:\fixture");
    for p in [r"\\host\share\x", r"/\host\share", r"//host/x", r"C:\other\x", r"\\.\pipe\x"] {
        assert!(workspace_path(root, p, false).is_err(), "{p}");
    }
    assert_eq!(workspace_path(root, r"C:/fixture/a.txt", false).unwrap(), "a.txt");

    let unc = Path::new(r"\\Truenas02\2026\project");
    assert_eq!(workspace_path(unc, r"\\Truenas02\2026\project/sub/a.txt", false).unwrap(), "sub/a.txt");
    assert!(workspace_path(unc, r"\\Truenas02\2026\other\a.txt", false).is_err());
    assert!(workspace_path(unc, r"\\attacker\share\a.txt", false).is_err());
}

#[test]
fn normalizes_only_within_workspace() {
    let root = Path::new(if cfg!(windows) { r"C:\fixture" } else { "/fixture" });
    assert_eq!(workspace_path(root, "nested/../report.txt", false).unwrap(), "report.txt");
    assert!(workspace_path(root, "../report.txt", false).is_err());
    assert!(workspace_path(root, ".git/config", false).is_err());
    #[cfg(unix)]
    assert_eq!(workspace_path(root, "nul.txt", false).unwrap(), "nul.txt");
}
