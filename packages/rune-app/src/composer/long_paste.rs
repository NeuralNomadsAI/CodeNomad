use super::draft::Attachment;
use crate::State;
use rune::Tx;
use rune::edit::TextEdit;
use std::ops::Range;
use std::sync::Arc;

// This bounds raw UTF-8 allocations. The transport also bounds the full, escaped JSON body.
pub(super) const MAX_BYTES: usize = codenomad_client::prompt::MAX_BODY_BYTES;
pub(super) const MAX_INLINE_FALLBACK_BYTES: usize = 32 * 1024;

enum Compact {
    Attached,
    Full,
    TooLarge,
}

pub(super) fn tokens(text: &str) -> impl Iterator<Item = (Range<usize>, u64)> + Clone + '_ {
    numbered_tokens(text, "pasted")
}

pub(super) fn numbered_tokens<'a>(
    text: &'a str,
    label: &'static str,
) -> impl Iterator<Item = (Range<usize>, u64)> + Clone + 'a {
    let mut offset = 0;
    text.split_inclusive(']').filter_map(move |chunk| {
        let end = offset + chunk.len();
        offset = end;
        let content = chunk.strip_suffix(']')?;
        let start = content.rfind('[')?;
        let token = content[start + 1..].trim();
        let (kind, count) = token.split_at_checked(label.len())?;
        if !kind.eq_ignore_ascii_case(label) {
            return None;
        }
        let count = count.trim_start().strip_prefix('#')?.trim();
        if count.is_empty() || !count.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        Some((end - chunk.len() + start..end, count.parse().ok()?))
    })
}

pub(super) fn next_id(used: impl Iterator<Item = u64> + Clone, incoming: u64) -> u64 {
    let largest = used.clone().max().unwrap_or(0).max(incoming);
    if let Some(id) = largest.checked_add(1) {
        return id;
    }
    // A literal marker can contain u64::MAX. Only the editor and retained parts reserve IDs.
    let taken: std::collections::BTreeSet<_> = used.collect();
    let mut id = 1;
    while taken.contains(&id) {
        id += 1;
    }
    id
}

pub(super) fn active_tokens(edit: &TextEdit) -> impl Iterator<Item = (Range<usize>, u64)> + '_ {
    tokens(&edit.text).filter(|(token, _)| {
        super::literal::ranges(edit).all(|span| token.end <= span.start || span.end <= token.start)
    })
}

pub(super) fn paste(s: &mut State, text: &str, tx: &mut Tx) -> bool {
    if codenomad_client::within_utf16_units(text, 150) && text.split('\n').nth(3).is_none() {
        return false;
    }
    insert(s, text, tx);
    true
}

pub(super) fn insert(s: &mut State, text: &str, tx: &mut Tx) -> bool {
    let accepted = match compact(s, text) {
        Compact::Attached => true,
        Compact::Full if text.len() <= MAX_INLINE_FALLBACK_BYTES => {
            let prior = s.draft.clone();
            super::literal::paste(&mut s.draft, text);
            let accepted = prompt_body_admissible(s);
            if !accepted {
                s.draft = prior;
            }
            accepted
        }
        Compact::Full | Compact::TooLarge => false,
    };
    if accepted {
        super::view::changed(s, tx);
    } else {
        crate::layout::announce_polite(tx, crate::strings::t("promptInput.attachFiles.errorTitle"));
    }
    accepted
}

fn compact(s: &mut State, text: &str) -> Compact {
    let Some(text) = normalize(text) else {
        return Compact::TooLarge;
    };
    let used = tokens(&s.draft.text).map(|(_, id)| id).chain(
        s.composer
            .draft
            .attachments
            .iter()
            .filter_map(|part| match part {
                Attachment::Pasted { id, .. } => Some(*id),
                _ => None,
            }),
    );
    let incoming = tokens(&text).map(|(_, id)| id).max().unwrap_or(0);
    let id = next_id(used, incoming);
    let part = Attachment::Pasted { id, text };
    let prior = s.draft.clone();
    insert_marker(&mut s.draft, &format!("[pasted #{id}]"));
    if !s.composer.draft.attach_for(&s.draft, part) {
        s.draft = prior;
        return Compact::Full;
    }
    let admissible = s.workspace_hooks.composer().pasted_draft_admissible;
    if !admissible(s) {
        s.draft = prior;
        s.composer.draft.attachments.pop();
        return Compact::Full;
    }
    if !prompt_body_admissible(s) {
        s.draft = prior;
        s.composer.draft.attachments.pop();
        return Compact::TooLarge;
    }
    Compact::Attached
}

pub(super) fn insert_marker(edit: &mut TextEdit, marker: &str) {
    edit.undo_group(|edit| {
        let (start, _) = edit.range();
        edit.paste(marker);
        let (end, _) = edit.range();
        let inherited: Vec<_> = edit
            .marks()
            .iter()
            .filter(|mark| mark.start < end && start < mark.end)
            .map(|mark| mark.mark.clone())
            .collect();
        if !inherited.is_empty() {
            edit.set_selection(start, end);
            for mark in inherited {
                edit.remove_mark(&mark);
            }
            edit.set_caret(end);
        }
    });
}

/// Replaces the chip's `[pasted #id]` marker with its text, kept literal like an inline paste.
/// The chip leaves with its marker; undo brings both back.
pub(super) fn expand_into_editor(s: &mut State, id: u64) -> bool {
    let Some(text) = s
        .composer
        .draft
        .attachments
        .iter()
        .find_map(|part| match part {
            Attachment::Pasted {
                id: candidate,
                text,
            } if *candidate == id => Some(text.clone()),
            _ => None,
        })
    else {
        return false;
    };
    let Some((marker, _)) = active_tokens(&s.draft).find(|(_, token)| *token == id) else {
        return false;
    };
    s.draft.set_selection(marker.start, marker.end);
    super::literal::paste(&mut s.draft, &text);
    true
}

pub(super) fn prompt_body_admissible(s: &State) -> bool {
    let text = &s.draft.text;
    if s.composer.shell_mode
        || super::btw::parse_btw(text).is_some()
        || super::slash_builtin::BuiltinKind::parse(text).is_some()
        || s.composer.picker.selected_command(text).is_some()
    {
        return true;
    }
    let delivery = super::actions::follow_up_delivery(
        s.phase.running(),
        crate::settings::queues_follow_ups(s),
        false,
    );
    s.composer.draft.fits_prompt(&s.draft, delivery)
}

fn normalize(text: &str) -> Option<Arc<str>> {
    // CRLF normalization can at most halve the input. Avoid copying anything larger.
    if text.len() > 2 * MAX_BYTES {
        return None;
    }
    if !text.contains('\r') {
        return (text.len() <= MAX_BYTES).then(|| Arc::from(text));
    }
    let normalized_len = text.len() - text.matches("\r\n").count();
    if normalized_len > MAX_BYTES {
        return None;
    }
    let mut normalized = String::with_capacity(normalized_len);
    let mut remaining = text;
    while let Some((before, after)) = remaining.split_once('\r') {
        normalized.push_str(before);
        normalized.push('\n');
        remaining = after.strip_prefix('\n').unwrap_or(after);
    }
    normalized.push_str(remaining);
    Some(Arc::from(normalized))
}

pub(super) fn expand(text: String, parts: &[Attachment]) -> Option<(String, Vec<Range<usize>>)> {
    let max_bytes = codenomad_client::prompt::MAX_BODY_BYTES;
    if !tokens(&text).any(|(_, id)| {
        parts.iter().any(
            |part| matches!(part, Attachment::Pasted { id: candidate, .. } if *candidate == id),
        )
    }) {
        return (text.len() <= max_bytes).then_some((text, Vec::new()));
    }
    expand_bounded(&text, parts, max_bytes)
}

pub(super) fn expand_bounded(
    text: &str,
    parts: &[Attachment],
    max_bytes: usize,
) -> Option<(String, Vec<Range<usize>>)> {
    let mut result = String::new();
    let mut offset = 0;
    let mut spans = Vec::new();
    for (range, id) in tokens(text) {
        let Some(Attachment::Pasted { text: pasted, .. }) = parts.iter().find(
            |part| matches!(part, Attachment::Pasted { id: candidate, .. } if *candidate == id),
        ) else {
            continue;
        };
        if result
            .len()
            .saturating_add(range.start - offset)
            .saturating_add(pasted.len())
            > max_bytes
        {
            return None;
        }
        result.push_str(&text[offset..range.start]);
        spans.push(result.len()..result.len() + pasted.len());
        result.push_str(pasted);
        offset = range.end;
    }
    if offset == 0 {
        return (text.len() <= max_bytes).then(|| (text.to_owned(), spans));
    }
    if result.len().saturating_add(text.len() - offset) > max_bytes {
        return None;
    }
    result.push_str(&text[offset..]);
    Some((result, spans))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::{draft::Draft, draft_storage::SavedParts};
    use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};

    #[test]
    fn native_paste_replaces_the_selection_and_sends_one_inline_expansion() {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.draft = rune::TextEdit::new("before selection after");
        let (out, input) = codenomad_client::bounded(1);
        s.commands = Some(out);
        let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            s.draft.set_selection(7, 16);
            tx.focus("composer", false);
        });
        let clipboard = rune::clipboard::memory();
        let text = "first\r\n@./literal [pasted #8]\r\nthird\r\nlast 🦀";
        clipboard.set_text(text);
        rt.use_clipboard(&clipboard);
        rt.physical_input(PhysicalInput::Key {
            key: PhysicalKeyCode::KeyV,
            mods: Mods {
                cmd: true,
                ctrl: !cfg!(target_os = "macos"),
                ..Mods::default()
            },
            pressed: true,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "before [pasted #9] after");
        assert!(rt.find("attachment-0").is_some());
        rt.update(|s, _| s.draft.undo());
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "before selection after");
        assert!(rt.find("attachment-0").is_none());
        rt.update(|s, _| s.draft.redo());
        rt.frame(0.0);
        assert!(rt.find("attachment-0").is_some());
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter);
        rt.frame(0.0);
        let crate::transport::Command::Prompt(prompt) = input.try_recv().unwrap() else {
            panic!("expected ordinary prompt");
        };
        assert_eq!(
            prompt.text,
            format!("before {} after", text.replace("\r\n", "\n"))
        );
        assert!(prompt.files.is_empty());
        assert!(input.try_recv().is_err());
    }

    #[test]
    fn removing_a_chip_refocuses_the_editor_for_keyboard_undo() {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        let mut rt = Runtime::new(s, crate::view, (800.0, 650.0), Env::new(false, 1.0));
        rt.update(|_, tx| tx.focus("composer", false));
        let long = "line 1\nline 2\nline 3\nline 4";
        rt.paste(long);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find("remove-0").expect("visible chip control");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.draft.text.is_empty());
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.path.contains("/composer/"))
        );
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ctrl: !cfg!(target_os = "macos"),
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert!(rt.find("attachment-0").is_some());
        assert_eq!(
            rt.state
                .composer
                .draft
                .resolve_text(&rt.state.draft.text)
                .as_deref(),
            Some(long)
        );
    }

    #[test]
    fn expanding_a_chip_restores_its_text_literally_and_undo_brings_the_chip_back() {
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        let mut rt = Runtime::new(s, crate::view, (800.0, 650.0), Env::new(false, 1.0));
        rt.update(|_, tx| tx.focus("composer", false));
        let long = "line 1 @reviewer\nline 2 [pasted #1]\nline 3\nline 4";
        rt.paste(long);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        // The pasted text names #1 itself, so its chip takes #2.
        assert_eq!(rt.state.draft.text, "[pasted #2]");
        let (x, y) = rt.find("expand-0").expect("pasted chips offer Expand");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, long);
        assert!(rt.find("attachment-0").is_none());
        // The expanded text stays literal: its marker and mention are not resolved again.
        assert_eq!(
            rt.state
                .composer
                .draft
                .resolve_text(&rt.state.draft.text)
                .as_deref(),
            Some(long)
        );
        assert!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.path.contains("/composer/"))
        );
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ctrl: !cfg!(target_os = "macos"),
                ..Mods::default()
            },
        });
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "[pasted #2]");
        assert!(rt.find("attachment-0").is_some());
    }

    #[test]
    fn detached_pastes_leave_room_for_pasted_text_and_other_parts() {
        use crate::composer::draft::MAX_PARTS;
        let mut s = crate::init();
        let mut tx = Tx::default();
        let text = "test\nexisting\nclipboard\ncontents";
        for _ in 0..MAX_PARTS {
            assert!(paste(&mut s, text, &mut tx));
        }
        assert_eq!(s.composer.draft.active_count(&s.draft), MAX_PARTS);
        s.composer.draft.remove(&mut s.draft, 0);
        assert!(s.composer.draft.attach_for(
            &s.draft,
            Attachment::Device {
                name: "device.txt".into(),
                mime: "text/plain".into(),
                bytes: Arc::from([]),
                token: None,
            }
        ));
        assert_eq!(s.composer.draft.active_count(&s.draft), MAX_PARTS);
        s.composer.draft.remove(&mut s.draft, 1);
        assert!(paste(&mut s, text, &mut tx));
        assert!(s.draft.text.contains("[pasted #65]"));
        assert_eq!(s.composer.draft.active_count(&s.draft), MAX_PARTS);
        assert_eq!(s.composer.draft.attachments.len(), MAX_PARTS + 2);
    }

    #[test]
    fn large_paste_keeps_normalized_text_out_of_the_editor_and_in_the_prompt() {
        let mut s = crate::init();
        let long = format!(
            "{}[pasted #18446744073709551615]\r\nlast\ron its own line",
            "é".repeat(140_000)
        );
        assert!(paste(&mut s, &long, &mut Tx::default()));
        assert_eq!(s.draft.text, "[pasted #1]");
        let (prompt, _) = s
            .composer
            .draft
            .prepare(
                &s.draft,
                "msg-large",
                codenomad_client::prompt::Delivery::Steer,
            )
            .unwrap();
        assert_eq!(prompt.text, long.replace("\r\n", "\n").replace('\r', "\n"));
        assert!(prompt.files.is_empty());
    }

    #[test]
    fn normalized_byte_budget_is_inclusive_and_oversized_pastes_leave_the_editor_unchanged() {
        use codenomad_client::prompt::{Delivery, Prompt};
        let mut s = crate::init();
        let mut tx = Tx::default();
        assert!(s.composer.draft.attach(Attachment::Device {
            name: "image".into(),
            mime: "image/png".into(),
            bytes: Arc::from([1, 2, 3, 4]),
            token: None,
        }));
        let id = codenomad_client::prompt::message_id().unwrap();
        let (empty, _) = s
            .composer
            .draft
            .prepare(&s.draft, &id, Delivery::Steer)
            .unwrap();
        let overhead = serde_json::to_vec(&empty).unwrap().len();
        let mut input = "x".repeat(MAX_BYTES - overhead - 2);
        input.push_str("\r\n");
        assert!(paste(&mut s, &input, &mut tx));
        assert_eq!(s.draft.text, "[pasted #1]");
        let (Prompt { text, .. }, _) = s
            .composer
            .draft
            .prepare(&s.draft, &id, Delivery::Steer)
            .unwrap();
        assert_eq!(text.len(), MAX_BYTES - overhead - 1);
        assert!(text.ends_with('\n'));
        assert!(
            s.composer
                .draft
                .prepare(&s.draft, &id, Delivery::Queue)
                .is_none()
        );
        assert!(paste(&mut s, &"y".repeat(1024), &mut tx));
        assert_eq!(s.draft.text, "[pasted #1]");
        input.push('x');
        s.draft.set_selection(0, s.draft.text.len());
        assert!(paste(&mut s, &input, &mut tx));
        assert_eq!(s.draft.text, "[pasted #1]");
        assert_eq!(s.composer.draft.attachments.len(), 2);
    }

    #[test]
    fn a_paste_exceeding_the_wire_budget_after_escaping_is_refused() {
        let mut s = crate::init();
        s.draft = TextEdit::new("/unknown-command ");
        let input = "\\".repeat(MAX_BYTES / 2);
        assert!(paste(&mut s, &input, &mut Tx::default()));
        assert_eq!(s.draft.text, "/unknown-command ");
        assert!(s.composer.draft.attachments.is_empty());
    }

    #[test]
    fn compact_paste_at_the_end_of_inline_paste_keeps_its_own_marker() {
        let mut s = crate::init();
        let large = "x".repeat(200);
        let inline = format!(" @./literal {}", "y".repeat(180));
        let small = "\nline 1\nline 2\nline 3";
        let mut tx = Tx::default();
        assert!(paste(&mut s, &large, &mut tx));
        super::super::literal::paste(&mut s.draft, &inline);
        assert!(paste(&mut s, small, &mut tx));
        assert_eq!(s.draft.text, format!("[pasted #1]{inline}[pasted #2]"));
        assert_eq!(
            active_tokens(&s.draft)
                .map(|(_, id)| id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        let expected = format!("{large}{inline}{small}");
        let saved = SavedParts::capture(&s.composer.draft, false, &s.draft)
            .unwrap()
            .encode();
        let (restored, missing) = SavedParts::decode(&saved).unwrap().restore();
        assert!(!missing);
        let mut edit = TextEdit::new(&s.draft.text);
        super::super::literal::restore(&mut edit, &restored.literal_spans);
        assert_eq!(
            restored
                .prepare(
                    &edit,
                    "msg-adjacent",
                    codenomad_client::prompt::Delivery::Steer
                )
                .unwrap()
                .0
                .text,
            expected
        );
        s.draft.undo();
        assert_eq!(s.draft.text, format!("[pasted #1]{inline}"));
        s.draft.redo();
        assert_eq!(
            s.composer
                .draft
                .prepare(
                    &s.draft,
                    "msg-adjacent",
                    codenomad_client::prompt::Delivery::Steer
                )
                .unwrap()
                .0
                .text,
            expected
        );
    }

    #[test]
    fn raw_fallback_protects_literals_but_resolves_the_real_mentions_around_it() {
        use codenomad_client::prompt::Delivery;
        let mut s = crate::init();
        assert!(
            s.composer
                .draft
                .attach(Attachment::Path("./project".into()))
        );
        assert!(
            s.composer
                .draft
                .attach(Attachment::Agent("reviewer".into()))
        );
        assert!(s.composer.draft.attach(Attachment::Pasted {
            id: 1,
            text: Arc::from("must stay literal")
        }));
        s.draft = rune::TextEdit::new("@./project INSERT @reviewer @project");
        s.draft.set_selection(11, 17);
        // Exhaust the retained-entry budget without adding tokens to the editor.
        for id in 2..=128 {
            assert!(s.composer.draft.attach_for(
                &s.draft,
                Attachment::Pasted {
                    id,
                    text: Arc::from("unused")
                }
            ));
        }
        let raw = format!(
            "@./project @project @reviewer [pasted #1]\n{}",
            "x".repeat(150)
        );
        assert!(paste(&mut s, &raw, &mut Tx::default()));
        assert!(s.draft.text.contains(&raw));
        let draft = &s.composer.draft;
        let (prompt, _) = draft.prepare(&s.draft, "msg-raw", Delivery::Steer).unwrap();
        let before = format!("./project {raw} ");
        assert_eq!(prompt.text, format!("{before}@reviewer ./project"));
        assert_eq!(
            prompt.agents[0].mention.as_ref().unwrap().start,
            before.encode_utf16().count()
        );
        s.draft.undo();
        assert_eq!(s.draft.text, "@./project INSERT @reviewer @project");
        s.draft.redo();
        assert_eq!(
            draft
                .prepare(&s.draft, "msg-raw", Delivery::Steer)
                .unwrap()
                .0,
            prompt
        );
    }

    #[test]
    fn inline_provenance_survives_draft_serialization() {
        let mut s = crate::init();
        assert!(s.composer.draft.attach(Attachment::Pasted {
            id: 1,
            text: Arc::from("detached")
        }));
        let raw = "@./literal\n\n\n[ pasted #1 ]";
        super::super::literal::paste(&mut s.draft, raw);
        let saved = SavedParts::capture(&s.composer.draft, false, &s.draft)
            .unwrap()
            .encode();
        let (draft, missing) = SavedParts::decode(&saved).unwrap().restore();
        assert!(!missing);
        let mut reopened = rune::TextEdit::new(&s.draft.text);
        super::super::literal::restore(&mut reopened, &draft.literal_spans);
        let (prompt, _) = draft
            .prepare(
                &reopened,
                "msg-raw",
                codenomad_client::prompt::Delivery::Steer,
            )
            .unwrap();
        assert_eq!(prompt.text, raw);
    }

    #[test]
    fn saved_pastes_expand_only_as_tokens_and_are_removable() {
        let mut original = Draft::default();
        assert!(original.attach(Attachment::Pasted {
            id: 8,
            text: Arc::from("@./literal @reviewer [pasted #8] 🦀"),
        }));
        let json = SavedParts::capture(&original, false, &rune::TextEdit::new("[pasted #8]"))
            .unwrap()
            .encode();
        let parts = SavedParts::decode(&json).unwrap();
        assert!(parts.valid());
        let (mut draft, missing) = parts.restore();
        assert!(!missing);
        assert_eq!(
            draft
                .resolve_text("see [ PASTED # 8 ] and [pasted #1]")
                .as_deref(),
            Some("see @./literal @reviewer [pasted #8] 🦀 and [pasted #1]")
        );
        assert!(draft.attach(Attachment::Agent("reviewer".into())));
        let (prompt, _) = draft
            .prepare(
                &rune::TextEdit::new("[pasted #8] @reviewer"),
                "msg-test",
                codenomad_client::prompt::Delivery::Steer,
            )
            .unwrap();
        let mention = prompt.agents[0].mention.as_ref().unwrap();
        let prefix = "@./literal @reviewer [pasted #8] 🦀 ";
        assert_eq!(prompt.text, format!("{prefix}@reviewer"));
        assert_eq!(mention.start, prefix.encode_utf16().count());
        let mut edit = rune::TextEdit::new("left [pasted #8] right");
        draft.remove(&mut edit, 0);
        assert_eq!(edit.text, "left  right");
        let (saved, _) = SavedParts::capture(&draft, false, &edit).unwrap().restore();
        assert_eq!(saved.attachments, [Attachment::Agent("reviewer".into())]);
        edit.undo();
        assert_eq!(edit.text, "left [pasted #8] right");
        assert_eq!(
            draft.resolve_text(&edit.text).as_deref(),
            Some("left @./literal @reviewer [pasted #8] 🦀 right")
        );
        edit.redo();
        assert_eq!(
            draft.resolve_text(&edit.text).as_deref(),
            Some("left  right")
        );
        draft.remove(&mut edit, 1);
        assert!(!draft.can_send(&rune::TextEdit::new("")));
    }

    #[test]
    fn draft_review_paste_at_real_message_id_wire_limit_is_accepted() {
        use codenomad_client::prompt::{Delivery, message_id};
        let mut s = crate::init();
        let id = message_id().unwrap();
        let draft = &s.composer.draft;
        let (empty, _) = draft.prepare(&s.draft, &id, Delivery::Steer).unwrap();
        let overhead = serde_json::to_vec(&empty).unwrap().len();
        let text = "x".repeat(MAX_BYTES - overhead);
        assert!(paste(&mut s, &text, &mut Tx::default()));
        assert_eq!(s.draft.text, "[pasted #1]");
        let (prompt, _) = s
            .composer
            .draft
            .prepare(&s.draft, &id, Delivery::Steer)
            .unwrap();
        assert_eq!(prompt.text.len(), text.len());
    }
}
