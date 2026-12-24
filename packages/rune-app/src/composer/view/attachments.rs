use super::input::{attachment_removed, changed};
use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{
    attachment, catalogue, composer as theme_composer,
    timeline::icons as timeline_icons,
    window_control::{CloseKind, close_button},
    workspace_tree::{self, icons as tree_icons},
};
use std::rc::Rc;

/// The chip label and glyph of a file of this device.
pub(crate) fn device_chip(
    locale: &'static str,
    name: &str,
    mime: &str,
    bytes: usize,
) -> (String, workspace_tree::ActionGlyph) {
    let byte_count = bytes.to_string();
    let label = catalogue::format(
        locale,
        "promptInput.attachFiles.deviceDetail",
        &[("name", name), ("bytes", byte_count.as_str())],
    );
    let glyph = if mime.starts_with("image/") {
        &tree_icons::IMAGE
    } else {
        workspace_tree::entry_icon(name, None)
    };
    (label, glyph)
}

pub(super) fn section(s: &State, scope: &Rc<()>, locale: &'static str) -> Option<El> {
    let pasted = std::cell::OnceCell::new();
    let mut attachments = s
        .composer
        .draft
        .attachments
        .iter()
        .enumerate()
        .filter(|(_, part)| {
            let super::super::draft::Attachment::Pasted { id, .. } = part else {
                return true;
            };
            pasted
                .get_or_init(|| {
                    super::super::long_paste::active_tokens(&s.draft)
                        .map(|(_, id)| id)
                        .collect::<std::collections::BTreeSet<_>>()
                })
                .contains(id)
        })
        .peekable();
    attachments.peek()?;
    let mut chips = theme_composer::attachments_bar();
    for (index, item) in attachments {
        use super::super::draft::Attachment;
        let (label, glyph, kind_description) = match item {
            Attachment::Pasted { id, .. } => (
                format!("{} #{id}", t("messagePart.pastedText.summary")),
                Some(&tree_icons::FILE_TEXT),
                None,
            ),
            Attachment::Agent(name) => (format!("@{name}"), Some(&timeline_icons::BOT), None),
            Attachment::Skill { name, .. } => {
                (name.clone(), None, Some(t("promptInput.skills.title")))
            }
            Attachment::Project {
                name,
                path,
                directory,
                ..
            } => {
                let detail = catalogue::format(
                    locale,
                    "promptInput.attachFiles.projectDetail",
                    &[("path", path.as_str())],
                );
                let label = if path.ends_with(name.as_str()) {
                    detail
                } else {
                    format!("{detail} ({name})")
                };
                (
                    label,
                    Some(workspace_tree::entry_icon(name, directory.then_some(false))),
                    None,
                )
            }
            Attachment::Path(path) => (
                catalogue::format(
                    locale,
                    "promptInput.attachFiles.projectDetail",
                    &[("path", path.as_str())],
                ),
                Some(workspace_tree::entry_icon(path, None)),
                None,
            ),
            Attachment::Device {
                name,
                mime,
                bytes,
                token,
            } => {
                let (detail, glyph) = device_chip(locale, name, mime, bytes.len());
                let label = match token {
                    Some(token) if token != name => format!("{detail} ({token})"),
                    _ => detail,
                };
                (label, Some(glyph), None)
            }
        };
        let captured = item.clone();
        let remove_label = t("sessionView.attachments.removeAriaLabel");
        let remove = close_button(
            CloseKind::Dismiss,
            remove_label,
            screen::action_tx(scope, move |s, tx| {
                if s.composer.draft.attachments.get(index) == Some(&captured) {
                    s.composer.draft.remove(&mut s.draft, index);
                    attachment_removed(s, tx);
                    tx.focus("composer", false);
                }
            }),
        )
        .key(format!("remove-{index}"));
        let actions = match item {
            Attachment::Pasted { id, .. } => {
                let id = *id;
                let expand = theme_composer::expand_icon_button(
                    format!("expand-{index}"),
                    t("sessionView.attachments.expandPastedTextAriaLabel"),
                    t("sessionView.attachments.insertPastedTextTitle"),
                    screen::action_tx(scope, move |s, tx| {
                        if super::super::long_paste::expand_into_editor(s, id) {
                            changed(s, tx);
                            tx.focus("composer", false);
                        }
                    }),
                );
                theme_composer::chip_actions(expand, remove)
            }
            _ => remove,
        };
        let mut chip =
            attachment::chip(&label, glyph, Some(actions)).key(format!("attachment-{index}"));
        if let Some(description) = kind_description {
            chip = chip.description_static(description);
        }
        chips = chips.child(chip);
    }
    Some(theme_composer::attachments_section(chips))
}
