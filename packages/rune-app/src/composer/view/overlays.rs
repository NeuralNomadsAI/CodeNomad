use super::super::picker::{Item, item_key};
use super::input::choose;
use crate::{State, strings::t};
use codenomad_client::files::EntryKind;
use rune::{El, Tx, col};
use rune_theme_codenomad::{composer::prompt_picker, layout::Layout};

pub fn overlays(s: &State, layer: &mut Vec<El>) {
    let scope = s.input_scope.clone();
    super::super::btw::overlay(s, layer);
    super::super::live_voice::overlay(s, layer);
    super::super::selectors::agent_overlay(s, layer);
    super::super::model_picker::overlay(s, layer);
    super::thinking::thinking_overlay(s, &scope, layer);
    let picker = &s.composer.picker;
    if s.composer.shell_mode || !picker.open() {
        return;
    }
    let measured_width = s.tool_diff_preferences.composer_bounds.get()[2];
    let panel_width = if measured_width.is_finite() && measured_width > 0.0 {
        measured_width + 2.0
    } else {
        s.shell.width()
    };
    let entries_scope = picker.entries_scope();
    let mut list = col().key("prompt-picker-items").full_width();
    let mut last_section: Option<&'static str> = None;

    for (index, item) in picker.entries.iter().enumerate() {
        let (section_id, section_title) = match item {
            Item::Command(_) => ("commands", t("unifiedPicker.sections.commands")),
            Item::Media(_) => ("attachments", t("unifiedPicker.sections.attachments")),
            Item::File(_) | Item::FileRange(_, _) => ("files", t("unifiedPicker.sections.files")),
            Item::Agent(_) => ("agents", t("unifiedPicker.sections.agents")),
            Item::Skill(_) => ("skills", t("unifiedPicker.sections.skills")),
        };
        if last_section != Some(section_id) {
            list = list.child(prompt_picker::section_heading(
                format!("prompt-picker-section-{section_id}"),
                section_title,
                last_section.is_some(),
            ));
            last_section = Some(section_id);
        }
        let selected = index == picker.selected;
        let click_scope = scope.clone();
        let click_entries = entries_scope.clone();
        let move_scope = scope.clone();
        let move_entries = entries_scope.clone();
        let on_press = move |s: &mut State, tx: &mut Tx| {
            if s.current_scope(&click_scope) && s.composer.picker.same_entries(&click_entries) {
                choose(s, tx, index, false, false);
                tx.focus("composer", false);
            }
        };
        let on_pointer_move = move |s: &mut State, _, tx: &mut Tx| {
            if !s.current_scope(&move_scope) || !s.composer.picker.activate(index, &move_entries) {
                tx.live_only();
            }
        };
        let row_key = item_key(index);
        let row_el = match item {
            Item::Command(cmd) => {
                let primary = format!("/{}", cmd.name);
                let desc = (!cmd.description.trim().is_empty()).then_some(cmd.description.as_str());
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Command,
                    &primary,
                    desc,
                    None,
                    &primary,
                    selected,
                    on_press,
                )
            }
            Item::File(file) => {
                let is_dir = file.kind == EntryKind::Directory;
                let (primary, secondary) = split_display_path(&file.path, is_dir);
                let kind = if is_dir {
                    prompt_picker::RowKind::Folder
                } else {
                    prompt_picker::RowKind::File
                };
                prompt_picker::picker_row(
                    row_key,
                    kind,
                    &primary,
                    secondary.as_deref(),
                    None,
                    &file.path,
                    selected,
                    on_press,
                )
            }
            Item::FileRange(file, range) => {
                let (primary, secondary) = split_display_path(&file.path, false);
                let primary = range.display_label(&primary);
                let accessible = range.display_label(&file.path);
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::File,
                    &primary,
                    secondary.as_deref(),
                    None,
                    &accessible,
                    selected,
                    on_press,
                )
            }
            Item::Agent(agent) => {
                let desc =
                    (!agent.description.trim().is_empty()).then_some(agent.description.as_str());
                let badge = (!agent.primary).then(|| t("unifiedPicker.badge.subagent"));
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Agent,
                    &agent.name,
                    desc,
                    badge,
                    &agent.name,
                    selected,
                    on_press,
                )
            }
            Item::Media(media) => {
                let (primary, secondary, accessible) = media.display_row();
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::File,
                    &primary,
                    secondary.as_deref(),
                    None,
                    &accessible,
                    selected,
                    on_press,
                )
            }
            Item::Skill(skill) => {
                let desc =
                    (!skill.description.trim().is_empty()).then_some(skill.description.as_str());
                prompt_picker::picker_row(
                    row_key,
                    prompt_picker::RowKind::Skill,
                    &skill.name,
                    desc,
                    None,
                    &skill.name,
                    selected,
                    on_press,
                )
            }
        };
        list = list.child(row_el.on_pointer_move_local(on_pointer_move));
    }

    if picker.entries.is_empty() {
        let empty = t(if picker.loading() {
            "unifiedPicker.loading.searching"
        } else if picker.error() {
            "promptInput.skills.error"
        } else {
            "unifiedPicker.empty"
        });
        list = list.child(prompt_picker::empty_row(empty));
    }

    let title = t(if picker.slash() {
        "unifiedPicker.title.command"
    } else {
        "unifiedPicker.title.mention"
    });
    let loading_note = (picker.loading() && !picker.entries.is_empty())
        .then(|| t("unifiedPicker.loading.searching"));
    prompt_picker::popover::<State>(
        "prompt-picker",
        "session-composer",
        panel_width,
        s.shell.width(),
        title,
        loading_note,
        prompt_picker::scroll_list(list, picker.on_manual_scroll()),
        layer,
    );
}

fn split_display_path(raw: &str, directory: bool) -> (String, Option<String>) {
    let trimmed = raw.trim_end_matches('/');
    if trimmed == "." || trimmed.is_empty() {
        return (
            format!(". {}", t("unifiedPicker.sections.workspaceRoot")),
            None,
        );
    }
    let (parent, name) = match trimmed.rsplit_once('/') {
        Some((parent, name)) if !name.is_empty() => (Some(parent), name),
        _ => (None, trimmed),
    };
    let primary = if directory {
        format!("{name}/")
    } else {
        name.to_owned()
    };
    let secondary = parent.filter(|p| !p.is_empty()).map(|p| format!("{p}/"));
    (primary, secondary)
}
