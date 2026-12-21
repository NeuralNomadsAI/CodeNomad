use super::{
    device::ImageTarget,
    draft::{Attachment, MAX_FILE, MAX_FILES, MAX_PARTS, MAX_TOTAL},
    picker::LineRange,
};
use crate::{
    State,
    backend::Backend,
    platform::{self, reads::cancellable},
    strings::locale,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded, files::FileError, git::Worktrees, http::Http,
};
use rune::Tx;
use rune_theme_codenomad::{catalogue, layout};
use std::{collections::HashSet, ops::Range, rc::Rc, sync::Arc};

const MAX_TOKEN_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SnapshotError {
    TooLarge,
    Limit,
    Binary,
    LineRange,
    Unreadable,
}

pub(super) struct Pending {
    _cancel: Sender<()>,
    reply: Receiver<Result<Arc<[u8]>, SnapshotError>>,
    target: ImageTarget,
    binding_scope: Rc<()>,
    replace_range: Range<usize>,
    workspace: String,
    session: String,
    client: Http,
    host_directory: String,
    display_name: String,
}

impl Pending {
    fn is_current_quick(&self, s: &mut State) -> bool {
        if !self.target.matches_quick(s)
            || !Rc::ptr_eq(&s.composer.picker.binding_scope(), &self.binding_scope)
            || s.draft.is_composing()
            || s.composer.shell_mode
            || s.draft.text.get(self.replace_range.clone()).is_none()
        {
            return false;
        }
        resolve_preview_scope(s).is_some_and(|(backend, host_directory)| {
            backend.workspace == self.workspace
                && backend.session == self.session
                && backend.client.same_connection(&self.client)
                && codenomad_client::same_server_path(host_directory, &self.host_directory)
        })
    }
}

pub(super) fn start(
    s: &mut State,
    replace_range: Range<usize>,
    path: String,
    lines: LineRange,
    tx: &mut Tx,
) {
    if !super::device::available(s)
        || s.composer.shell_mode
        || s.composer.device.busy()
        || s.draft.is_composing()
    {
        return;
    }
    s.composer.picker.close(&s.draft.text);
    s.composer.device.clear_notice();
    let display_name = format!("{path}{}", lines.suffix());
    if display_name.len() > MAX_TOKEN_BYTES || s.draft.text.get(replace_range.clone()).is_none() {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    }
    let may_dedup = s.composer.draft.attachments.iter().any(|part| {
        matches!(
            part,
            Attachment::Device {
                name,
                mime,
                token: Some(_),
                ..
            } if name == &display_name && mime == "text/plain"
        )
    });
    if !may_dedup {
        let (count, total) = s.composer.draft.inline_usage();
        if count >= MAX_FILES
            || s.composer.draft.active_count(&s.draft) >= MAX_PARTS
            || total >= MAX_TOTAL
        {
            set_error(s, &display_name, SnapshotError::Limit, tx);
            return;
        }
    }
    let Some((req_backend, host_directory)) =
        resolve_preview_scope(s).map(|(backend, dir)| (backend.clone(), dir.to_owned()))
    else {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    };
    let platform = req_backend.client.server_platform();
    if !valid_relative_path(&path, &host_directory, platform.as_deref()) {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    }

    let target = ImageTarget::capture(s);
    let binding_scope = s.composer.picker.binding_scope();
    let workspace = req_backend.workspace.clone();
    let session = req_backend.session.clone();
    let client = req_backend.client.clone();
    let (cancel, cancelled) = bounded(1);
    let (out, reply) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let req_dir = host_directory.clone();
    platform::spawn(async move {
        let Some(_slot) = reads.visible(&cancelled).await else {
            return;
        };
        let Some(result) = cancellable(&cancelled, req_backend.preview_file(&req_dir, &path)).await
        else {
            return;
        };
        let outcome = match result {
            Ok(preview) => {
                if preview.workspace_id != req_backend.workspace || preview.path != path {
                    Err(SnapshotError::Unreadable)
                } else {
                    slice_lines(&preview.bytes, lines).and_then(|sliced| {
                        if sliced.len() > MAX_FILE {
                            Err(SnapshotError::Limit)
                        } else {
                            Ok(Arc::from(sliced.as_bytes()))
                        }
                    })
                }
            }
            Err(error) => Err(classify_preview_error(error)),
        };
        if out.send(outcome).await.is_ok() {
            wake();
        }
    });

    s.composer.device.range_snapshot = Some(Pending {
        _cancel: cancel,
        reply,
        target,
        binding_scope,
        replace_range,
        workspace,
        session,
        client,
        host_directory,
        display_name,
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = s.composer.device.range_snapshot.take() else {
        return false;
    };
    if !pending.is_current_quick(s) {
        return true;
    }
    match pending.reply.try_recv() {
        Ok(result) => {
            if pending.target.matches(&ImageTarget::capture(s)) {
                finish(s, pending, result, tx);
            }
            true
        }
        Err(TryRecvError::Empty) => {
            s.composer.device.range_snapshot = Some(pending);
            false
        }
        Err(TryRecvError::Closed) => {
            if pending.target.matches(&ImageTarget::capture(s)) {
                set_error(s, &pending.display_name, SnapshotError::Unreadable, tx);
            }
            true
        }
    }
}

fn finish(s: &mut State, pending: Pending, result: Result<Arc<[u8]>, SnapshotError>, tx: &mut Tx) {
    let display_name = pending.display_name;
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(error) => {
            set_error(s, &display_name, error, tx);
            return;
        }
    };

    if let Some(existing_token) = s
        .composer
        .draft
        .attachments
        .iter()
        .find_map(|part| match part {
            Attachment::Device {
                name,
                mime,
                bytes: existing,
                token: Some(token),
            } if name == &display_name
                && mime == "text/plain"
                && existing.as_ref() == bytes.as_ref() =>
            {
                Some(token.clone())
            }
            _ => None,
        })
    {
        let prior_edit = s.draft.clone();
        insert_token(&mut s.draft, pending.replace_range, &existing_token);
        if !super::long_paste::prompt_body_admissible(s) {
            s.draft = prior_edit;
            set_error(s, &display_name, SnapshotError::Limit, tx);
            return;
        }
        s.composer.bump_draft_epoch(&s.draft);
        super::draft_changed(s, tx);
        return;
    }

    let Some(token) = range_marker(
        &s.draft.text,
        &pending.replace_range,
        &s.composer.draft.attachments,
        &display_name,
    ) else {
        set_error(s, &display_name, SnapshotError::Limit, tx);
        return;
    };

    let prior_edit = s.draft.clone();
    let prior_draft = s.composer.draft.clone();
    insert_token(&mut s.draft, pending.replace_range, &token);
    let attached = s.composer.draft.attach_for(
        &s.draft,
        Attachment::Device {
            name: display_name.clone(),
            mime: "text/plain".into(),
            bytes,
            token: Some(token),
        },
    );
    if !attached
        || !super::long_paste::prompt_body_admissible(s)
        || !super::attachment_draft_admissible(s)
    {
        s.draft = prior_edit;
        s.composer.draft = prior_draft;
        set_error(s, &display_name, SnapshotError::Limit, tx);
        return;
    }
    s.composer.bump_draft_epoch(&s.draft);
    super::draft_changed(s, tx);
}

fn insert_token(edit: &mut rune::edit::TextEdit, replace_range: Range<usize>, token: &str) {
    edit.set_selection(replace_range.start, replace_range.end);
    super::long_paste::insert_marker(edit, &format!("{token} "));
}

fn parse_marker_index(raw: &str) -> Option<u64> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok().filter(|&n| n >= 2)
}

fn collect_used_marker_indices(haystack: &str, prefix: &str, used: &mut HashSet<u64>) {
    for (pos, _) in haystack.match_indices(prefix) {
        let rest = &haystack[pos + prefix.len()..];
        if rest.starts_with(']') {
            used.insert(1);
        } else if let Some(after_hash) = rest.strip_prefix(" #")
            && let Some(end) = after_hash.bytes().take(21).position(|b| b == b']')
            && let Some(index) = parse_marker_index(&after_hash[..end])
        {
            used.insert(index);
        }
    }
}

fn range_marker(
    text: &str,
    replace_range: &Range<usize>,
    attachments: &[Attachment],
    display_name: &str,
) -> Option<String> {
    let prefix = format!("[./{display_name}");
    if prefix.len() + 1 > MAX_TOKEN_BYTES {
        return None;
    }
    let before = text.get(..replace_range.start).unwrap_or("");
    let after = text.get(replace_range.end..).unwrap_or("");
    let mut used = HashSet::new();
    collect_used_marker_indices(before, &prefix, &mut used);
    collect_used_marker_indices(after, &prefix, &mut used);
    for part in attachments {
        if let Attachment::Device {
            token: Some(token), ..
        } = part
            && let Some(rest) = token.strip_prefix(&prefix)
        {
            if rest == "]" {
                used.insert(1);
            } else if let Some(num) = rest.strip_prefix(" #").and_then(|s| s.strip_suffix(']'))
                && let Some(index) = parse_marker_index(num)
            {
                used.insert(index);
            }
        }
    }
    let candidate = if !used.contains(&1) {
        format!("{prefix}]")
    } else {
        let index = (2u64..).find(|n| !used.contains(n))?;
        format!("{prefix} #{index}]")
    };
    (candidate.len() <= MAX_TOKEN_BYTES).then_some(candidate)
}

fn resolve_preview_scope(s: &State) -> Option<(&Backend, &str)> {
    let picker_backend = s.composer.picker.backend()?;
    let mention_dir = s.composer.picker.mentions_directory()?;
    if !codenomad_client::absolute_server_path(mention_dir) || crate::git::placement_unconfirmed(s)
    {
        return None;
    }
    if let Some((git_backend, host_dir)) = crate::git::file_link_scope(s) {
        if git_backend.workspace != picker_backend.workspace
            || git_backend.session != picker_backend.session
            || !git_backend.client.same_connection(&picker_backend.client)
        {
            return None;
        }
        if let Some(inventory) = crate::git::worktrees_inventory(s) {
            let mapped = map_known_inventory(inventory, mention_dir, crate::git::placement(s))?;
            return Some((git_backend, mapped));
        }
        return codenomad_client::same_server_path(mention_dir, host_dir)
            .then_some((git_backend, host_dir));
    }
    if crate::git::placement(s).is_some() || crate::git::worktrees_inventory(s).is_some() {
        return None;
    }
    let session_dir = picker_backend.session_directory.as_deref()?;
    codenomad_client::same_server_path(mention_dir, session_dir)
        .then_some((picker_backend, mention_dir))
}

fn map_known_inventory<'a>(
    inventory: &'a Worktrees,
    mention_dir: &str,
    active_slug: Option<&str>,
) -> Option<&'a str> {
    let slug = active_slug?;
    let tree = inventory
        .trees
        .iter()
        .find(|tree| tree.slug == slug && !tree.missing)?;
    let matches_service = tree
        .service_directory
        .as_deref()
        .is_some_and(|path| codenomad_client::same_server_path(path, mention_dir));
    let matches_host = codenomad_client::same_server_path(&tree.directory, mention_dir);
    (matches_service || matches_host).then_some(tree.directory.as_str())
}

fn valid_relative_path(path: &str, directory: &str, platform: Option<&str>) -> bool {
    if path.is_empty()
        || path.len() > MAX_TOKEN_BYTES
        || path.starts_with('/')
        || path.contains('\\')
        || (!directory.starts_with('/') && codenomad_client::absolute_server_path(path))
    {
        return false;
    }
    let windows_host = matches!(platform, Some("win32")) || !directory.starts_with('/');
    let case_insensitive_git = !matches!(platform, Some("linux"));
    path.split('/').all(|segment| {
        if segment.is_empty()
            || matches!(segment, "." | "..")
            || segment == ".git"
            || (case_insensitive_git && segment.eq_ignore_ascii_case(".git"))
            || segment.chars().any(char::is_control)
        {
            return false;
        }
        if windows_host {
            if segment.ends_with(['.', ' '])
                || segment
                    .chars()
                    .any(|c| matches!(c, ':' | '*' | '?' | '<' | '>' | '|' | '"'))
            {
                return false;
            }
            let stem = segment.split('.').next().unwrap_or_default();
            if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
                .iter()
                .any(|reserved| stem.eq_ignore_ascii_case(reserved))
            {
                return false;
            }
            if stem.get(..3).is_some_and(|prefix| {
                prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT")
            }) && matches!(
                stem.get(3..),
                Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            ) {
                return false;
            }
        }
        true
    })
}

fn classify_preview_error(error: crate::history::Error) -> SnapshotError {
    match error.downcast_ref::<FileError>() {
        Some(FileError::TooLarge) => SnapshotError::TooLarge,
        _ => SnapshotError::Unreadable,
    }
}

/// Strictly decodes UTF-8 without NUL (stripping a leading UTF-8 BOM, matching
/// `files::document::content`) and returns the borrowed positive inclusive line slice
/// while preserving internal line endings.
pub(super) fn slice_lines(bytes: &[u8], range: LineRange) -> Result<&str, SnapshotError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SnapshotError::Binary)?;
    if text.contains('\0') {
        return Err(SnapshotError::Binary);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let start_line = usize::try_from(range.start).map_err(|_| SnapshotError::LineRange)?;
    let end_line = usize::try_from(range.end).map_err(|_| SnapshotError::LineRange)?;
    let (mut start_byte, mut end_byte, mut offset) = (None, None, 0);
    for (index, chunk) in text.split_inclusive('\n').enumerate() {
        let line = index + 1;
        if line == start_line {
            start_byte = Some(offset);
        }
        if line == end_line {
            let trimmed = chunk
                .strip_suffix("\r\n")
                .or_else(|| chunk.strip_suffix('\n'))
                .unwrap_or(chunk);
            end_byte = Some(offset + trimmed.len());
            break;
        }
        offset += chunk.len();
    }
    let slice = start_byte
        .zip(end_byte)
        .and_then(|(start, end)| text.get(start..end))
        .ok_or(SnapshotError::LineRange)?;
    if slice.is_empty() || slice.bytes().all(|b| matches!(b, b'\r' | b'\n')) {
        return Err(SnapshotError::LineRange);
    }
    Ok(slice)
}

fn error_notice(name: &str, error: SnapshotError) -> String {
    let key = match error {
        SnapshotError::TooLarge => "promptInput.attachFiles.rejected.previewTooLarge",
        SnapshotError::Limit => "promptInput.attachFiles.rejected.limit",
        SnapshotError::Binary => "promptInput.attachFiles.rejected.binary",
        SnapshotError::LineRange => "promptInput.attachFiles.rejected.lineRange",
        SnapshotError::Unreadable => "promptInput.attachFiles.rejected.unreadable",
    };
    catalogue::format(locale(), key, &[("name", name)])
}

fn set_error(s: &mut State, name: &str, error: SnapshotError, tx: &mut Tx) {
    let message = error_notice(name, error);
    layout::announce_polite(tx, message.as_str());
    s.composer.device.set_notice(message);
}

#[cfg(test)]
pub(super) fn seed_pending_for_test(s: &mut State) {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let (cancel, _cancelled) = bounded(1);
    let (_out, reply) = bounded(1);
    s.composer.device.range_snapshot = Some(Pending {
        _cancel: cancel,
        reply,
        target: ImageTarget::capture(s),
        binding_scope: s.composer.picker.binding_scope(),
        replace_range: 0..s.draft.text.len(),
        workspace: "ws_1".into(),
        session: "ses_1".into(),
        client: backend.client,
        host_directory: "/project".into(),
        display_name: "src/main.rs#1".into(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_positive_inclusive_lines_preserving_internal_line_endings_and_rejecting_invalid() {
        assert_eq!(
            slice_lines(b"one\ntwo\nthree\n", LineRange { start: 2, end: 2 }),
            Ok("two")
        );
        assert_eq!(
            slice_lines(b"one\r\ntwo\r\nthree\r\n", LineRange { start: 1, end: 2 }),
            Ok("one\r\ntwo")
        );
        assert_eq!(
            slice_lines(b"one\r\ntwo\nthree", LineRange { start: 1, end: 3 }),
            Ok("one\r\ntwo\nthree")
        );
        assert_eq!(
            slice_lines(
                "\u{feff}é\n🦀\n日本語\n".as_bytes(),
                LineRange { start: 2, end: 3 }
            ),
            Ok("🦀\n日本語")
        );
        assert_eq!(
            slice_lines(b"a\n\nc\n", LineRange { start: 1, end: 3 }),
            Ok("a\n\nc")
        );
        assert_eq!(
            slice_lines(b"a\n\nc\n", LineRange { start: 2, end: 2 }),
            Err(SnapshotError::LineRange)
        );
        assert_eq!(
            slice_lines(b"a\nb\n", LineRange { start: 2, end: 3 }),
            Err(SnapshotError::LineRange)
        );
        assert_eq!(
            slice_lines(b"a\nb\n", LineRange { start: 3, end: 3 }),
            Err(SnapshotError::LineRange)
        );
        assert_eq!(
            slice_lines(b"", LineRange { start: 1, end: 1 }),
            Err(SnapshotError::LineRange)
        );
        assert_eq!(
            slice_lines(b"\xef\xbb\xbf", LineRange { start: 1, end: 1 }),
            Err(SnapshotError::LineRange)
        );
        assert_eq!(
            slice_lines(b"\x89PNG\r\n\x1a\n", LineRange { start: 1, end: 1 }),
            Err(SnapshotError::Binary)
        );
        assert_eq!(
            slice_lines(b"hello\0world\n", LineRange { start: 1, end: 1 }),
            Err(SnapshotError::Binary)
        );
    }

    #[test]
    fn validates_relative_paths_against_git_segments_backslashes_controls_and_host_rules() {
        assert!(valid_relative_path("src/main.rs", "/repo", Some("linux")));
        assert!(valid_relative_path(".gitignore", "/repo", Some("linux")));
        assert!(valid_relative_path(
            ".github/workflows/ci.yml",
            "D:/repo",
            Some("win32")
        ));
        assert!(valid_relative_path(
            "notes d'été/café (v2) #1 %.txt",
            "D:/repo",
            Some("win32")
        ));
        assert!(valid_relative_path(".GIT/file", "/repo", Some("linux")));
        for bad in [
            "",
            ".",
            "..",
            "src/../a.rs",
            "/etc/passwd",
            ".git",
            ".git/config",
            "sub/.git/HEAD",
            "a/b/.git",
            "src\\main.rs",
            "src/a\0b.rs",
            "src/a\nb.rs",
            "src/a\tb.rs",
            "src/\x1b.rs",
        ] {
            assert!(
                !valid_relative_path(bad, "/repo", Some("linux")),
                "linux must reject {bad:?}"
            );
        }
        for bad_case in [".GIT", "sub/.Git/config"] {
            assert!(!valid_relative_path(bad_case, "/repo", Some("darwin")));
            assert!(!valid_relative_path(bad_case, "/repo", None));
            assert!(!valid_relative_path(bad_case, "D:/repo", Some("win32")));
        }
        for bad_win in ["CON", "sub/nul.txt", "COM1.rs", "LPT¹", "a:b.rs", "trail "] {
            assert!(
                !valid_relative_path(bad_win, "D:/repo", Some("win32")),
                "windows must reject {bad_win:?}"
            );
        }
    }

    #[test]
    fn range_marker_picks_first_free_index_in_one_pass_and_enforces_token_bound() {
        let mut draft = String::from("[./a.rs#1] ");
        for i in 2..=25 {
            draft.push_str(&format!("[./a.rs#1 #{i}] "));
        }
        draft.push_str("@a#1");
        let start = draft.len() - 4;
        let end = draft.len();
        assert_eq!(
            range_marker(&draft, &(start..end), &[], "a.rs#1").as_deref(),
            Some("[./a.rs#1 #26]")
        );
        assert_eq!(
            range_marker("[./a.rs#10] @a#1", &(12..16), &[], "a.rs#1").as_deref(),
            Some("[./a.rs#1]")
        );
        let huge = format!("{}.rs#1", "a".repeat(MAX_TOKEN_BYTES));
        assert_eq!(range_marker("@a#1", &(0..4), &[], &huge), None);
    }

    #[test]
    fn maps_service_directory_strictly_through_owned_non_missing_inventory_without_root_fallback() {
        use codenomad_client::git::{Repository, Worktree};
        let tree = |slug: &str, dir: &str, svc: &str, missing: bool| Worktree {
            slug: slug.into(),
            label: None,
            directory: dir.into(),
            service_directory: Some(svc.into()),
            branch: None,
            head: None,
            missing,
        };
        let inventory = Worktrees {
            repository: Repository::Git,
            trees: vec![
                tree("root", "D:/repo", "/mnt/d/repo", false),
                tree("wt-1", "D:/repo-wt1", "/mnt/d/repo-wt1", false),
                tree("wt-gone", "D:/repo-gone", "/mnt/d/repo-gone", true),
            ],
            default_directory: Some("D:/repo".into()),
            non_removable: Default::default(),
        };
        assert_eq!(
            map_known_inventory(&inventory, "/mnt/d/repo-wt1", Some("wt-1")),
            Some("D:/repo-wt1")
        );
        assert_eq!(
            map_known_inventory(&inventory, "D:/repo-wt1", Some("wt-1")),
            Some("D:/repo-wt1")
        );
        assert_eq!(
            map_known_inventory(&inventory, "/mnt/d/repo-gone", Some("wt-gone")),
            None
        );
        assert_eq!(
            map_known_inventory(&inventory, "/mnt/d/unowned", Some("wt-1")),
            None
        );
        assert_eq!(
            map_known_inventory(&inventory, "/mnt/d/repo", Some("wt-1")),
            None
        );
        assert_eq!(
            map_known_inventory(&inventory, "/mnt/d/repo-wt1", None),
            None
        );
    }
}
