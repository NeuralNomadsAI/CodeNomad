//! Pure-Rust bounded line counter and binary sniff for untracked working-tree files.
use super::super::TWO_MIB;
use super::parse::Counts;
use crate::fs_util;
use std::path::Path;

const BINARY_SNIFF_BYTES: usize = 8 * 1024;
pub(super) const MAX_UNTRACKED_COUNT_BYTES: usize = TWO_MIB;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Pure-Rust equivalent of `git diff --numstat --no-index -- /dev/null <file>` for untracked
/// working-tree files. Validates `rel` lexically first, walks every path component with
/// `symlink_metadata` rejecting symlinks and Windows reparse points before any canonicalization
/// or open, opens without following links, caps reads at `max_bytes`, detects binary files via
/// a NUL byte in the first 8 KiB, and counts lines identically to Git.
pub(super) fn count_untracked_file(base: &Path, rel: &str, max_bytes: usize) -> Option<Counts> {
    use std::io::Read;

    let rel = fs_util::git_relative(rel).ok()?;
    let mut cur = base.to_path_buf();
    let mut components = Path::new(&rel).components().peekable();
    let mut has_leaf = false;
    #[cfg(unix)]
    let mut leaf_id = None;
    while let Some(comp) = components.next() {
        match comp {
            std::path::Component::Normal(part) => cur.push(part),
            _ => return None,
        }
        let meta = std::fs::symlink_metadata(&cur).ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return None;
            }
        }
        if meta.file_type().is_symlink() {
            return None;
        }
        if components.peek().is_some() {
            if !meta.is_dir() {
                return None;
            }
        } else {
            if !meta.is_file() || meta.len() > max_bytes as u64 {
                return None;
            }
            has_leaf = true;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                leaf_id = Some((meta.dev(), meta.ino()));
            }
        }
    }
    if !has_leaf {
        return None;
    }

    crate::fs_util::links::guard(base, &rel).ok()?;
    let real = crate::fs_util::paths::canonicalize(&cur).ok()?;
    if !real.starts_with(base) || real == base {
        return None;
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(&cur).ok()?;
    let file_meta = file.metadata().ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if file_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if Some((file_meta.dev(), file_meta.ino())) != leaf_id {
            return None;
        }
    }
    if !file_meta.is_file() || file_meta.len() > max_bytes as u64 {
        return None;
    }

    let mut buf = [0u8; BINARY_SNIFF_BYTES];
    let mut total = 0usize;
    let mut newlines = 0u64;
    let mut last_byte = 0u8;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if total < BINARY_SNIFF_BYTES {
            let sniff_end = n.min(BINARY_SNIFF_BYTES - total);
            if memchr::memchr(0, &chunk[..sniff_end]).is_some() {
                return Some((0, 0, true));
            }
        }
        total = total.checked_add(n)?;
        if total > max_bytes {
            return None;
        }
        newlines += memchr::memchr_iter(b'\n', chunk).count() as u64;
        last_byte = chunk[n - 1];
    }
    if total == 0 {
        return Some((0, 0, false));
    }
    let lines = newlines + u64::from(last_byte != b'\n');
    Some((lines, 0, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_untracked_file_matches_git_numstat_and_rejects_links_and_special_paths() {
        let top = crate::shared::test_dir("untracked-line-counter");
        let repo = top.join("repo");
        let outside = top.join("outside");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let base = dunce::canonicalize(&repo).unwrap();

        std::fs::write(base.join("empty.txt"), b"").unwrap();
        std::fs::write(base.join("single_nl.txt"), b"\n").unwrap();
        std::fs::write(base.join("trailing_nl.txt"), b"one\ntwo\n").unwrap();
        std::fs::write(base.join("no_trailing_nl.txt"), b"one\ntwo").unwrap();
        std::fs::write(base.join("single_no_nl.txt"), b"solo").unwrap();
        std::fs::write(base.join("crlf_nl.txt"), b"a\r\nb\r\n").unwrap();
        std::fs::write(base.join("crlf_no_nl.txt"), b"a\r\nb").unwrap();
        std::fs::write(base.join("sub/nested.txt"), b"x\ny\nz\n").unwrap();
        std::fs::write(base.join("binary.bin"), b"header\0payload\nline2\n").unwrap();
        let mut late_nul = vec![b'a'; BINARY_SNIFF_BYTES];
        late_nul.push(b'\n');
        late_nul.push(0);
        std::fs::write(base.join("late_nul.txt"), &late_nul).unwrap();
        std::fs::write(base.join("oversized.txt"), vec![b'x'; 64]).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret\n").unwrap();

        assert_eq!(count_untracked_file(&base, "empty.txt", MAX_UNTRACKED_COUNT_BYTES), Some((0, 0, false)));
        assert_eq!(count_untracked_file(&base, "single_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((1, 0, false)));
        assert_eq!(count_untracked_file(&base, "trailing_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "no_trailing_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "single_no_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((1, 0, false)));
        assert_eq!(count_untracked_file(&base, "crlf_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "crlf_no_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "sub/nested.txt", MAX_UNTRACKED_COUNT_BYTES), Some((3, 0, false)));
        assert_eq!(count_untracked_file(&base, "binary.bin", MAX_UNTRACKED_COUNT_BYTES), Some((0, 0, true)));
        assert_eq!(count_untracked_file(&base, "late_nul.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "oversized.txt", 32), None);
        assert_eq!(count_untracked_file(&base, "sub", MAX_UNTRACKED_COUNT_BYTES), None);
        assert_eq!(count_untracked_file(&base, "../outside/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join(".git/config"), b"[core]\n").unwrap();
        assert_eq!(count_untracked_file(&base, ".git/config", MAX_UNTRACKED_COUNT_BYTES), None);

        // Symlink / junction escape pointing outside the repository (and broken/missing targets)
        // must be rejected before canonicalization or open.
        #[cfg(windows)]
        {
            let junction = base.join("out-junction");
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&junction)
                .arg(&outside)
                .output()
                .unwrap();
            assert!(status.status.success(), "mklink /J failed");
            assert_eq!(count_untracked_file(&base, "out-junction", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "out-junction/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);

            // Junction pointing to a removed external directory (dangling reparse point) is rejected cleanly.
            let gone = top.join("gone-outside");
            std::fs::create_dir_all(&gone).unwrap();
            let dangling_junction = base.join("dangling-junction");
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&dangling_junction)
                .arg(&gone)
                .output()
                .unwrap();
            assert!(status.status.success(), "mklink /J dangling failed");
            std::fs::remove_dir(&gone).unwrap();
            assert_eq!(count_untracked_file(&base, "dangling-junction/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);

            if std::os::windows::fs::symlink_file(outside.join("secret.txt"), base.join("sym.txt")).is_ok() {
                assert_eq!(count_untracked_file(&base, "sym.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            }
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.txt"), base.join("sym.txt")).unwrap();
            std::os::unix::fs::symlink(&outside, base.join("sym-dir")).unwrap();
            std::os::unix::fs::symlink(top.join("nonexistent-outside/file.txt"), base.join("dangling.txt")).unwrap();
            assert_eq!(count_untracked_file(&base, "sym.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "sym-dir", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "sym-dir/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "dangling.txt", MAX_UNTRACKED_COUNT_BYTES), None);
        }

        let _ = std::fs::remove_dir_all(&top);
    }
}
