use std::{
    collections::HashSet,
    fs::{self, File, Metadata, OpenOptions},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const STALE_AGE: Duration = Duration::from_secs(60 * 60);
const REPARSE_POINT: u32 = 0x400;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SHARE_READ_WRITE: u32 = 0x3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Best-effort cleanup of Rune's detached Windows installer staging folders.
pub fn cleanup_stale_stages(root: &Path) {
    let candidates = stale_stages(root, SystemTime::now());
    if !candidates.is_empty()
        && let Some(live) = live_processes()
    {
        remove_inactive(root, candidates, &live);
    }
}

fn live_processes() -> Option<HashSet<u32>> {
    let tasklist = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/tasklist.exe");
    let output = Command::new(tasklist)
        .args(["/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let csv = String::from_utf8_lossy(&output.stdout);
    let mut processes = HashSet::new();
    for line in csv.lines().filter(|line| !line.trim().is_empty()) {
        let (_, fields) = line.trim().strip_prefix('"')?.split_once("\",\"")?;
        let (pid, _) = fields.split_once("\",\"")?;
        processes.insert(pid.parse().ok()?);
    }
    processes.contains(&std::process::id()).then_some(processes)
}

fn plain(meta: &Metadata) -> bool {
    meta.file_attributes() & REPARSE_POINT == 0
}

fn stale_stages(root: &Path, now: SystemTime) -> Vec<(u32, PathBuf)> {
    if !fs::symlink_metadata(root).is_ok_and(|meta| plain(&meta) && meta.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let mut fields = name.to_str()?.strip_prefix("stage-")?.split('-');
            let pid: u32 = fields.next()?.parse().ok()?;
            fields.next()?.parse::<u64>().ok()?;
            let nanos: u64 = fields.next()?.parse().ok()?;
            if pid == 0 || nanos == 0 || fields.next().is_some() {
                return None;
            }
            let created = UNIX_EPOCH + Duration::from_nanos(nanos);
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            (plain(&meta)
                && meta.is_dir()
                && now.duration_since(created).ok()? >= STALE_AGE
                && now.duration_since(meta.modified().ok()?).ok()? >= STALE_AGE)
                .then(|| (pid, entry.path()))
        })
        .collect()
}

fn remove_inactive(root: &Path, candidates: Vec<(u32, PathBuf)>, live: &HashSet<u32>) {
    let Some(_root) = open_plain_directory(root, SHARE_READ_WRITE) else {
        return;
    };
    for (pid, dir) in candidates {
        // The producer owns the stage until CreateProcess completes; the detached
        // installer then runs directly from the staged image.
        if live.contains(&pid) || !codenomad_windows_install::running_under(&dir).is_empty() {
            continue;
        }
        let Ok(mut entries) = fs::read_dir(&dir) else {
            continue;
        };
        let entry = entries.next();
        if entries.next().is_some() {
            continue;
        }
        drop(entries);
        // Hold the directory open without sharing until its payload is gone.
        // A probe that closes first leaves a race with a new directory lock.
        let Some(directory) = open_plain_directory(&dir, 0) else {
            continue;
        };
        if let Some(entry) = entry {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let path = entry.path();
            let Some(name) = name.to_str() else { continue };
            if !(name == "payload.part"
                || name.starts_with("codenomad-rune-update-") && name.ends_with(".exe"))
                || !fs::symlink_metadata(&path).is_ok_and(|meta| plain(&meta) && meta.is_file())
            {
                continue;
            }
            let file_available = exclusive(&path, OPEN_REPARSE_POINT).is_some();
            if !file_available || fs::remove_file(path).is_err() {
                continue;
            }
        }
        drop(directory);
        let _ = fs::remove_dir(dir);
    }
}

fn open_plain_directory(path: &Path, share: u32) -> Option<File> {
    // Validate the opened object. A junction substituted after enumeration must
    // never turn this handle into a lock on the junction's target.
    let directory = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    directory
        .metadata()
        .ok()
        .filter(|meta| plain(meta) && meta.is_dir())?;
    Some(directory)
}

fn exclusive(path: &Path, flags: u32) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(flags)
        .open(path)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_keeps_live_locked_and_unrelated_paths() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rune-stage-sweep-{ts}"));
        let stage = |pid, seq, file| {
            let dir = root.join(format!("stage-{pid}-{seq}-{ts}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(file), "payload").unwrap();
            dir
        };
        let dead = u32::MAX;
        let live = std::process::id();
        let obsolete = stage(dead, 0, "codenomad-rune-update-2.0.0.exe");
        let running = stage(live, 1, "payload.part");
        let locked = stage(dead, 2, "payload.part");
        let unrelated = stage(dead, 3, "unrelated");
        let locked_dir = stage(dead, 4, "payload.part");
        let directory = open_plain_directory(&locked_dir, 0).unwrap();
        let file = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(locked.join("payload.part"))
            .unwrap();
        assert!(stale_stages(&root, SystemTime::now()).is_empty());
        let later = SystemTime::now() + STALE_AGE;
        let processes = live_processes().expect("tasklist reports live processes");
        remove_inactive(&root, stale_stages(&root, later), &processes);
        assert!(!obsolete.exists());
        assert!(running.is_dir());
        assert!(locked.join("payload.part").is_file());
        assert!(locked_dir.join("payload.part").is_file());
        assert!(unrelated.is_dir());
        drop(file);
        drop(directory);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sweep_skips_a_detached_installer_even_after_its_producer_has_exited() {
        use std::process::Stdio;

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rune-stage-installer-{ts}"));
        let runner = root.join(format!("stage-{}-0-{ts}", u32::MAX));
        fs::create_dir_all(&runner).unwrap();
        let installer = runner.join("codenomad-rune-update-2.0.0.exe");
        fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe"),
            &installer,
        )
        .unwrap();
        let mut child = Command::new(&installer)
            .current_dir(&runner)
            .args(["/d", "/q", "/k"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let later = SystemTime::now() + STALE_AGE;
        remove_inactive(&root, stale_stages(&root, later), &HashSet::new());
        let retained = installer.is_file();
        let _ = child.kill();
        child.wait().unwrap();
        remove_inactive(&root, stale_stages(&root, later), &HashSet::new());
        assert!(retained);
        assert!(!runner.exists());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_stage_replaced_with_a_junction_after_listing_cannot_redirect_cleanup() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rune-stage-junction-{ts}"));
        let name = format!("stage-{}-0-{ts}", u32::MAX);
        let path = root.join(&name);
        let original = root.join("original");
        let target = root.join("other");
        fs::create_dir_all(&original).unwrap();
        fs::create_dir(&target).unwrap();
        let payload = target.join("payload.part");
        fs::write(&payload, "keep").unwrap();
        fs::rename(&original, &path).unwrap();
        let stale = stale_stages(&root, SystemTime::now() + STALE_AGE);
        assert_eq!(stale, [(u32::MAX, path.clone())]);
        fs::rename(&path, &original).unwrap();
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let output = Command::new(powershell)
            .current_dir(&root)
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "New-Item -ErrorAction Stop -ItemType Junction -Path ./{name} -Target ./other"
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        remove_inactive(&root, stale, &HashSet::new());
        assert_eq!(fs::read_to_string(payload).unwrap(), "keep");
        fs::remove_dir(path).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
