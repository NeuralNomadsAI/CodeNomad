use super::super::picker::item_key;
use super::input::{changed, key};
use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::layout;

pub(super) fn editor(
    s: &State,
    bounds: rune_theme_codenomad::interruption::SessionLayout,
    caret_pins: crate::chat::ComposerCaretPins,
) -> El {
    #[cfg(target_arch = "wasm32")]
    super::super::web_bang::install();
    let locked = s.composer_editing_locked();
    #[cfg(not(target_arch = "wasm32"))]
    let input_key = "input";
    #[cfg(target_arch = "wasm32")]
    let input_key = format!("input-{}", s.web_composer_input_epoch);
    s.composer.draft_was_empty.set(s.draft.text.is_empty());
    let shell_description = s
        .composer
        .shell_mode
        .then(|| t("promptInput.overlay.shellModeActive"));
    let shell_status =
        shell_description.filter(|_| !bounds.scrolls_stack() && s.draft.text.is_empty());
    let placeholder = t(if s.composer.shell_mode {
        "promptInput.placeholder.shell"
    } else {
        "promptInput.placeholder.default"
    });
    let mut input = layout::composer_input(&s.draft, placeholder)
        .key(input_key)
        .label(t("rune.prompt"));
    if let Some(status) = shell_description {
        input = input.description_static(status);
    }
    let scroll = s.tool_diff_preferences.composer_scroll.clone();
    if locked {
        return layout::composer_field_with_status(
            input.disabled(true),
            bounds,
            false,
            move |y, max| {
                scroll.set((y, max));
            },
            None,
            None,
            s.composer.shell_mode,
            shell_status,
        )
        .key("composer");
    }
    if !s.composer.shell_mode
        && s.composer.picker.open()
        && s.composer.picker.selected < s.composer.picker.entries.len()
    {
        input = input.active_descendant(item_key(s.composer.picker.selected));
    }
    let scope = s.input_scope.clone();
    let key_scope = scope.clone();
    let paste_scope = scope.clone();
    let input = input
        .on_edit(screen::edit(&scope, screen::Editor::Composer))
        .on_input_change(screen::action_tx(&scope, changed))
        .on_input_key(move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && key(s, event, tx)
        })
        .on_input_paste(move |s: &mut State, content, tx| {
            #[cfg(target_arch = "wasm32")]
            super::super::web_bang::clear();
            if !s.current_scope(&paste_scope) || s.composer_editing_locked() {
                return true;
            }
            // Native Ctrl+V reads the clipboard itself (`clipboard::request`); this hook hears the
            // field's edit-menu paste (the Android selection toolbar) and every web paste.
            if super::super::device::paste(s, content) {
                return true;
            }
            super::super::long_paste::paste(s, content.text(), tx)
        });
    // Without a target, a drop keeps Rune's paste into the focused field.
    #[cfg(target_arch = "wasm32")]
    let input = if super::super::device::available(s) {
        input.on_drop_file_handles(move |s: &mut State, files, _| {
            if s.current_scope(&scope) {
                super::super::device_picker::drop_handles(s, files);
            }
        })
    } else {
        input
    };
    #[cfg(not(target_arch = "wasm32"))]
    let input = {
        let physical_scope = scope.clone();
        let menu_scope = scope.clone();
        let menu_look = layout::popup_menu_look();
        input
            .on_physical_input(move |s: &mut State, event, tx| {
                s.current_scope(&physical_scope) && super::super::clipboard::physical(s, event, tx)
            })
            .on_secondary_press(move |s: &mut State, point, tx| {
                if s.current_scope(&menu_scope) {
                    super::super::clipboard::menu(s, (point.x, point.y), menu_look.clone(), tx);
                }
            })
            .on_drop_files(move |s: &mut State, paths, _| {
                if s.current_scope(&scope) {
                    super::super::device_picker::drop_files(s, paths);
                }
            })
    };
    crate::scroll_hover::track_other_scroller_hover(
        layout::composer_field_with_status(
            input,
            bounds,
            s.draft.focused,
            move |y, max| {
                scroll.set((y, max));
            },
            caret_pins.inner,
            caret_pins.stack,
            s.composer.shell_mode,
            shell_status,
        )
        .key("composer")
        .drawn_rect_into(&s.tool_diff_preferences.composer_bounds)
        .on_layout_tx(|s: &mut State, rect, tx| {
            if !s.screen.is_launcher() {
                crate::chat::ToolDiffPreferences::composer_field_layout(s, rect, tx);
            } else {
                tx.live_only();
            }
        }),
        crate::scroll_hover::HOVER_COMPOSER,
    )
}
