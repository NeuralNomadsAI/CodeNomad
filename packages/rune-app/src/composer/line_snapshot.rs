use super::{
    draft::{Attachment, MAX_FILE, MAX_FILES, MAX_PARTS, MAX_TOTAL},
    picker::LineRange,
};
use crate::{
    State,
    backend::Backend,
    platform::{self, reads::cancellable},
    strings::t,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    files::{FileError, Preview},
    git::Worktrees,
};
use rune::Tx;
use rune_theme_codenomad::layout;
use std::{ops::Range, rc::Rc, sync::Arc};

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
    reply: Receiver<Result<Preview, SnapshotError>>,
    scope: Rc<()>,
    binding_scope: Rc<()>,
    draft_epoch: u64,
    text: String,
    selection: (usize, usize),
    replace_range: Range<usize>,
    backend: Backend,
    host_directory: String,
    path: String,
    lines: LineRange,
}

impl Pending {
    fn display_name(&self) -> String {
        format!("{}{}", self.path, self.lines.suffix())
    }

    fn is_current(&self, s: &mut State) -> bool {
        if !s.current_scope(&self.scope)
            || !Rc::ptr_eq(&s.composer.picker.binding_scope(), &self.binding_scope)
            || s.draft.is_composing()
            || s.composer.shell_mode
            || !super::device::available(s)
            || s.composer.sync_draft_epoch(&s.draft) != self.draft_epoch
            || s.draft.text != self.text
            || s.draft.range() != self.selection
            || s.draft.text.get(self.replace_range.clone()).is_none()
        {
            return false;
        }
        resolve_preview_scope(s).is_some_and(|(backend, host_directory)| {
            backend.workspace == self.backend.workspace
                && backend.session == self.backend.session
                && backend.client.same_connection(&self.backend.client)
                && codenomad_client::same_server_path(&host_directory, &self.host_directory)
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
    if display_name.len() > 4096 || s.draft.text.get(replace_range.clone()).is_none() {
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
    let Some((backend, host_directory)) = resolve_preview_scope(s) else {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    };
    if !valid_relative_path(&path, &host_directory) {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    }

    let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
    let (cancel, cancelled) = bounded(1);
    let (out, reply) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    let req_dir = host_directory.clone();
    let req_path = path.clone();
    platform::spawn(async move {
        let Some(_slot) = reads.visible(&cancelled).await else {
            return;
        };
        let Some(result) =
            cancellable(&cancelled, req_backend.preview_file(&req_dir, &req_path)).await
        else {
            return;
        };
        let outcome = result.map_err(classify_preview_error);
        if out.send(outcome).await.is_ok() {
            wake();
        }
    });

    s.composer.device.range_snapshot = Some(Pending {
        _cancel: cancel,
        reply,
        scope: s.input_scope.clone(),
        binding_scope: s.composer.picker.binding_scope(),
        draft_epoch,
        text: s.draft.text.clone(),
        selection: s.draft.range(),
        replace_range,
        backend,
        host_directory,
        path,
        lines,
    });
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = s.composer.device.range_snapshot.take() else {
        return false;
    };
    if !pending.is_current(s) {
        return true;
    }
    match pending.reply.try_recv() {
        Ok(result) => {
            finish(s, pending, result, tx);
            true
        }
        Err(TryRecvError::Empty) => {
            s.composer.device.range_snapshot = Some(pending);
            false
        }
        Err(TryRecvError::Closed) => {
            let name = pending.display_name();
            set_error(s, &name, SnapshotError::Unreadable, tx);
            true
        }
    }
}

fn finish(s: &mut State, pending: Pending, result: Result<Preview, SnapshotError>, tx: &mut Tx) {
    let display_name = pending.display_name();
    let preview = match result {
        Ok(preview) => preview,
        Err(error) => {
            set_error(s, &display_name, error, tx);
            return;
        }
    };
    if preview.workspace_id != pending.backend.workspace || preview.path != pending.path {
        set_error(s, &display_name, SnapshotError::Unreadable, tx);
        return;
    }
    let sliced = match slice_lines(&preview.bytes, pending.lines) {
        Ok(text) => text,
        Err(error) => {
            set_error(s, &display_name, error, tx);
            return;
        }
    };
    let bytes: Arc<[u8]> = Arc::from(sliced.as_bytes());
    if bytes.len() > MAX_FILE {
        set_error(s, &display_name, SnapshotError::Limit, tx);
        return;
    }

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

    let token = range_marker(
        &s.draft.text,
        &pending.replace_range,
        &s.composer.draft.attachments,
        &display_name,
    );
    if token.len() > 4096 {
        set_error(s, &display_name, SnapshotError::Limit, tx);
        return;
    }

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

fn range_marker(
    text: &str,
    replace_range: &Range<usize>,
    attachments: &[Attachment],
    display_name: &str,
) -> String {
    let before = text.get(..replace_range.start).unwrap_or("");
    let after = text.get(replace_range.end..).unwrap_or("");
    let used = |candidate: &str| {
        before.contains(candidate)
            || after.contains(candidate)
            || attachments.iter().any(|part| match part {
                Attachment::Device {
                    token: Some(token), ..
                } => token == candidate,
                _ => false,
            })
    };
    let primary = format!("[./{display_name}]");
    if !used(&primary) {
        return primary;
    }
    let mut index = 2u64;
    loop {
        let candidate = format!("[./{display_name} #{index}]");
        if !used(&candidate) {
            return candidate;
        }
        index = index.saturating_add(1);
    }
}

fn resolve_preview_scope(s: &State) -> Option<(Backend, String)> {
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
            return Some((git_backend.clone(), mapped));
        }
        return codenomad_client::same_server_path(mention_dir, host_dir)
            .then(|| (git_backend.clone(), host_dir.to_owned()));
    }
    if crate::git::placement(s).is_some() || crate::git::worktrees_inventory(s).is_some() {
        return None;
    }
    let session_dir = picker_backend.session_directory.as_deref()?;
    codenomad_client::same_server_path(mention_dir, session_dir)
        .then(|| (picker_backend.clone(), mention_dir.to_owned()))
}

fn map_known_inventory(
    inventory: &Worktrees,
    mention_dir: &str,
    active_slug: Option<&str>,
) -> Option<String> {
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
    (matches_service || matches_host).then(|| tree.directory.clone())
}

fn valid_relative_path(path: &str, directory: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
        && (directory.starts_with('/')
            || (!path.contains('\\') && !codenomad_client::absolute_server_path(path)))
}

fn classify_preview_error(error: crate::history::Error) -> SnapshotError {
    match error.downcast_ref::<FileError>() {
        Some(FileError::TooLarge) => SnapshotError::TooLarge,
        _ => SnapshotError::Unreadable,
    }
}

/// Strictly decodes UTF-8 without NUL (stripping a leading UTF-8 BOM, matching
/// `files::document::content`) and returns the positive inclusive line slice while
/// preserving internal line endings.
pub(super) fn slice_lines(bytes: &[u8], range: LineRange) -> Result<String, SnapshotError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SnapshotError::Binary)?;
    if text.contains('\0') {
        return Err(SnapshotError::Binary);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.is_empty() {
        return Err(SnapshotError::LineRange);
    }
    let start_line = usize::try_from(range.start).map_err(|_| SnapshotError::LineRange)?;
    let end_line = usize::try_from(range.end).map_err(|_| SnapshotError::LineRange)?;
    let mut line_no = 0usize;
    let mut offset = 0usize;
    let mut start_byte = None;
    let mut end_byte = None;
    for chunk in text.split_inclusive('\n') {
        line_no += 1;
        let line_start = offset;
        offset += chunk.len();
        let line_end = chunk
            .strip_suffix("\r\n")
            .or_else(|| chunk.strip_suffix('\n'))
            .map_or(offset, |trimmed| line_start + trimmed.len());
        if line_no == start_line {
            start_byte = Some(line_start);
        }
        if line_no == end_line {
            end_byte = Some(line_end);
            break;
        }
    }
    let (Some(start), Some(end)) = (start_byte, end_byte) else {
        return Err(SnapshotError::LineRange);
    };
    let slice = text.get(start..end).ok_or(SnapshotError::LineRange)?;
    if slice.is_empty() || slice.bytes().all(|b| matches!(b, b'\r' | b'\n')) {
        return Err(SnapshotError::LineRange);
    }
    Ok(slice.to_owned())
}

fn error_notice(name: &str, error: SnapshotError) -> String {
    t(match error {
        SnapshotError::TooLarge => "promptInput.attachFiles.rejected.previewTooLarge",
        SnapshotError::Limit => "promptInput.attachFiles.rejected.limit",
        SnapshotError::Binary => "promptInput.attachFiles.rejected.binary",
        SnapshotError::LineRange => "promptInput.attachFiles.rejected.lineRange",
        SnapshotError::Unreadable => "promptInput.attachFiles.rejected.unreadable",
    })
    .replace("{name}", name)
}

fn set_error(s: &mut State, name: &str, error: SnapshotError, tx: &mut Tx) {
    let message = error_notice(name, error);
    layout::announce_polite(tx, &message);
    s.composer.device.set_notice(message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_positive_inclusive_lines_preserving_internal_line_endings_and_rejecting_invalid() {
        assert_eq!(
            slice_lines(b"one\ntwo\nthree\n", LineRange { start: 2, end: 2 }),
            Ok("two".into())
        );
        assert_eq!(
            slice_lines(b"one\r\ntwo\r\nthree\r\n", LineRange { start: 1, end: 2 }),
            Ok("one\r\ntwo".into())
        );
        assert_eq!(
            slice_lines(b"one\r\ntwo\nthree", LineRange { start: 1, end: 3 }),
            Ok("one\r\ntwo\nthree".into())
        );
        assert_eq!(
            slice_lines(
                "\u{feff}é\n🦀\n日本語\n".as_bytes(),
                LineRange { start: 2, end: 3 }
            ),
            Ok("🦀\n日本語".into())
        );
        assert_eq!(
            slice_lines(b"a\n\nc\n", LineRange { start: 1, end: 3 }),
            Ok("a\n\nc".into())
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
            map_known_inventory(&inventory, "/mnt/d/repo-wt1", Some("wt-1")).as_deref(),
            Some("D:/repo-wt1")
        );
        assert_eq!(
            map_known_inventory(&inventory, "D:/repo-wt1", Some("wt-1")).as_deref(),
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
