use super::cache::{Entry, intersects};
use super::parse::is_hunk;
use super::preferences::Preferences;
use crate::chat::{actions::Display, document::TOOL_LIMIT};
use crate::{
    State,
    components::diff::{self, DiffMode},
    content::Tool,
    screen,
    strings::{locale, t},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    catalogue,
    layout::{DrawnRect, Layout},
    markdown, transcript,
};
use std::{rc::Rc, sync::Arc};

pub(in crate::chat) fn candidate(tool: &Tool, patch: &str) -> bool {
    matches!(tool.name.as_str(), "edit" | "patch")
        && !(tool.name == "patch"
            && tool.metadata["files"]
                .as_array()
                .is_some_and(|files| files.len() > 1))
        && matches!(tool.status.as_str(), "running" | "completed")
        && structured_candidate(patch)
}

pub(in crate::chat) fn structured_candidate(patch: &str) -> bool {
    patch.encode_utf16().nth(TOOL_LIMIT).is_none() && patch.lines().any(is_hunk)
}

pub(in crate::chat) fn body(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    patch: &str,
    path: &str,
    fallback: impl FnOnce() -> El,
) -> El {
    render_body(s, message, key, tool, patch, path, true, None, fallback)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::chat) fn patch_file_body(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    patch: &str,
    path: &str,
    copy_text: String,
    fallback: impl FnOnce() -> El,
) -> El {
    render_body(
        s,
        message,
        key,
        tool,
        patch,
        path,
        false,
        Some(copy_text),
        fallback,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_body(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    patch: &str,
    path: &str,
    show_title: bool,
    copy_text: Option<String>,
    fallback: impl FnOnce() -> El,
) -> El {
    let path = &path[..path.floor_char_boundary(path.len().min(4096))];
    let entry = s
        .transcript_display
        .diffs
        .entries
        .iter()
        .find(|entry| entry.key == key && entry.patch == patch && entry.file == path);
    let bounds = entry
        .and_then(|entry| entry.bounds.upgrade())
        .unwrap_or_else(|| Rc::new(DrawnRect::new([0.0; 4])));
    let wrap_key = format!("{key}-wrap");
    let content = match entry {
        Some(entry) if entry.lines > 0 => view(
            s,
            key,
            entry,
            show_title.then(|| path.rsplit(['/', '\\']).next().unwrap_or_default()),
            copy_text,
        ),
        _ => {
            let stamp = (
                Arc::as_ptr(tool) as usize,
                Rc::as_ptr(&s.input_scope) as usize,
                locale(),
                s.transcript_display.toggled(&wrap_key),
                s.transcript_display.steps(key),
            );
            markdown::hold_frame(format!("{key}-diff-fallback"), stamp, fallback)
        }
    };
    let scope = s.input_scope.clone();
    let message = message.to_owned();
    let key = key.to_owned();
    let patch = patch.to_owned();
    let path = path.to_owned();
    let tool = tool.clone();
    // The retry marker remounts on resize without moving the selected text's node.
    let retry = entry
        .is_none()
        .then_some(s.tool_diff_preferences.history_epoch);
    let card_key = format!(
        "{key}-card-{:p}-{:p}",
        Rc::as_ptr(&scope),
        Arc::as_ptr(&tool)
    );
    let drawn = bounds.clone();
    let admit = Rc::new(move |s: &mut State, tx: &mut Tx| {
        let wrap = !s.transcript_display.toggled(&wrap_key);
        let p = &s.tool_diff_preferences;
        let mode = p.effective_mode(s.transcript_display.compact_split(p.layout_epoch, &key));
        if intersects(bounds.get(), s.tool_diff_preferences.history_bounds.get())
            && s.current_scope(&scope)
            && s.messages.iter().find(|row| row.id == message).into_iter().flat_map(|row| &row.parts).any(|part|
                matches!(part, crate::content::Part::Tool(current) if Arc::ptr_eq(current, &tool)))
            && s.transcript_display
                .diffs
                .load(&key, &patch, &path, &bounds, p, (mode, wrap))
        {
            s.revision += 1;
        } else {
            tx.live_only();
        }
    });
    let enter = admit.clone();
    let retry_admit = admit.clone();
    col()
        .full_width()
        .key(card_key)
        .child(content)
        .children(retry.map(|epoch| {
            col()
                .key(format!("retry-{epoch}"))
                .on_drawn_layout_tx(move |s: &mut State, _, tx| retry_admit(s, tx))
        }))
        .drawn_rect_into(&drawn)
        .on_drawn_layout_tx(move |s: &mut State, _, tx| admit(s, tx))
        .on_visible(move |s: &mut State, visible, tx| {
            if visible {
                enter(s, tx)
            } else {
                tx.live_only()
            }
        })
}

fn view(s: &State, key: &str, entry: &Entry, path: Option<&str>, copy_text: Option<String>) -> El {
    let split = entry.state.mode() == DiffMode::Split;
    let wrapped = entry.state.wrap();
    let file = path
        .unwrap_or_default()
        .chars()
        .take(250)
        .collect::<String>();
    let title = if file.is_empty() {
        t("toolCall.diff.label").into()
    } else {
        catalogue::format(locale(), "toolCall.diff.label.withPath", &[("path", &file)])
    };
    let (read, write) = (key.to_owned(), key.to_owned());
    let mode_key = key.to_owned();
    let wrap_card = key.to_owned();
    let wrap_key = format!("{key}-wrap");
    let copy_source = copy_text.unwrap_or_else(|| entry.patch.clone());
    let copy_patch = markdown::copy_button(
        t("toolCall.diff.copyPatch"),
        screen::action_tx(&s.input_scope, move |s, tx| {
            s.transcript_display.children.cancel_copy();
            tx.copy(copy_source.as_str());
        }),
    )
    .key(format!("{key}-copy-patch"));
    let mode_btn = transcript::diff_mode_button(
        t(if split {
            "toolCall.diff.switchToUnified"
        } else {
            "toolCall.diff.switchToSplit"
        }),
        split,
        screen::action(&s.input_scope, move |s| {
            let mode = if split {
                DiffMode::Unified
            } else {
                DiffMode::Split
            };
            if !crate::settings::quick_preferences::set_tool_diff_mode(s, !split) {
                s.tool_diff_preferences.mode = mode;
            }
            if s.tool_diff_preferences.compact {
                s.transcript_display.set_compact_split(
                    s.tool_diff_preferences.layout_epoch,
                    &mode_key,
                    !split,
                );
            }
            Preferences::sync(s);
            s.revision += 1;
        }),
    )
    .key(format!("{key}-mode"));
    let wrap_btn = transcript::wrap_button(
        t(if wrapped || split {
            "toolCall.diff.disableWordWrap"
        } else {
            "toolCall.diff.enableWordWrap"
        }),
        wrapped || split,
        split,
        screen::action(&s.input_scope, move |s| {
            Display::toggle(s, &wrap_key);
            s.transcript_display
                .diffs
                .edit(&wrap_card)
                .set_wrap(!wrapped);
        }),
    )
    .key(format!("{key}-wrap"));
    transcript::diff_frame(
        t("toolCall.diff.viewMode.ariaLabel"),
        path.map(|_| title.as_str()),
        vec![copy_patch, mode_btn, wrap_btn],
        crate::chat::reading::inner_diff_scroller(
            markdown::diff_pane(
                diff::view(
                    s,
                    format!("{key}-diff"),
                    move |s| s.transcript_display.diffs.read(&read),
                    move |s| s.transcript_display.diffs.edit(&write),
                    None,
                ),
                entry.lines,
            ),
            !wrapped,
            entry.lines > 30,
        ),
    )
}
