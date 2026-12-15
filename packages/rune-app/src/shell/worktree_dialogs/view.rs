use super::{
    CREATE_CLOSE_KEY, CREATE_INPUT_KEY, DELETE_CLOSE_KEY,
    actions::{cause_and_next_step_keys, confirm_delete, copy_delete_error, submit_create},
    blocked_by_higher_modal, close_create, close_delete, is_composing, is_open, tree_display_label,
};
use crate::{
    State, screen,
    strings::{locale, t, with_locale},
};
use codenomad_client::worktrees::valid_new_worktree_slug;
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{
    catalogue, form_controls, layout,
    shell::notices::worktrees::{self as theme, DeleteErrorView, WorktreeOption},
};

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.mods == Mods::default() && event.key == Key::Escape {
        if !tx.key_repeat() {
            if s.shell.worktree_dialogs.create.is_some() {
                close_create(s, tx);
            } else {
                close_delete(s, tx);
            }
        }
        return true;
    }
    if s.shell.worktree_dialogs.create.is_some()
        && event.mods == Mods::default()
        && event.key == Key::Enter
        && !matches!(tx.focused(), Some(CREATE_CLOSE_KEY | theme::CREATE_CANCEL))
    {
        if !tx.key_repeat() {
            submit_create(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return None;
    }
    let render_locale = locale();
    let viewport = s.shell.worktree_dialogs.viewport;
    if let Some(dialog) = s.shell.worktree_dialogs.create.as_ref() {
        let scope = dialog.scope.clone();
        let input = form_controls::build_text_input(
            layout::hinted_field(
                &dialog.input,
                t("instanceShell.worktree.create.placeholder"),
            )
            .label(t("instanceShell.worktree.create.name"))
            .invalid(dialog.error.is_some())
            .autofill(rune::Autofill::Off)
            .on_edit({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope)
                        && let Some(d) = s.shell.worktree_dialogs.create.as_mut()
                    {
                        &mut d.input
                    } else {
                        &mut s.rejected_edit
                    }
                }
            })
            .on_change(screen::action_tx(&scope, |s, _| {
                if let Some(d) = s.shell.worktree_dialogs.create.as_mut() {
                    d.error = None;
                }
            }))
            .on_key({
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            })
            .on_submit(screen::action_tx(&scope, |s, tx| {
                with_locale(render_locale, || submit_create(s, tx));
            })),
        )
        .key(CREATE_INPUT_KEY);
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, close_create),
        )
        .key(CREATE_CLOSE_KEY);
        let confirm_disabled = dialog.submitting || !valid_new_worktree_slug(&dialog.input.text);
        let from_label = if s.shell.worktree_dialogs.inventory.is_some() {
            s.shell.worktree_dialogs.label_for_slug(&dialog.from_slug)
        } else {
            dialog.from_label.clone()
        };
        let source_summary = catalogue::format(
            render_locale,
            "sessionList.worktree.tooltip",
            &[("worktree", &from_label)],
        );
        return Some(theme::create_dialog(
            t("instanceShell.worktree.create.fromCurrentBranch"),
            t("instanceShell.worktree.create.description"),
            &source_summary,
            t("instanceShell.worktree.create.name"),
            input,
            dialog.error.as_deref(),
            close_control,
            t("alertDialog.actions.cancel"),
            t("instanceShell.worktree.create.action"),
            confirm_disabled,
            dialog.submitting,
            viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, close_create),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || submit_create(s, tx));
            }),
        ));
    }

    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_ref() {
        let scope = dialog.scope.clone();
        let target = dialog.selected_slug.clone();
        let trees = s.shell.worktree_dialogs.removable_trees();
        let owned_labels: Vec<(String, String)> = trees
            .iter()
            .map(|tree| (tree.slug.clone(), tree_display_label(tree)))
            .collect();
        let options: Vec<WorktreeOption<'_>> = owned_labels
            .iter()
            .map(|(slug, label)| WorktreeOption {
                slug,
                label,
                selected: *slug == dialog.selected_slug,
            })
            .collect();
        let selected_label = s
            .shell
            .worktree_dialogs
            .label_for_slug(&dialog.selected_slug);
        let target_summary = catalogue::format(
            render_locale,
            "instanceShell.worktree.delete.target",
            &[("slug", &selected_label)],
        );
        let error_view = dialog.error.as_ref().map(|err| {
            let (cause_key, next_key) =
                cause_and_next_step_keys(err.delete_kind(), dialog.can_force);
            let raw = if err.message.trim().is_empty() {
                t("instanceShell.worktree.delete.error.fallback")
            } else {
                err.message.as_str()
            };
            DeleteErrorView {
                title: t("instanceShell.worktree.delete.error.title"),
                cause_label: t("instanceShell.worktree.delete.error.causeLabel"),
                cause: t(cause_key),
                next_step_label: t("instanceShell.worktree.delete.error.nextStepLabel"),
                next_step: t(next_key),
                raw_message: raw,
                copy_raw_label: t("instanceShell.worktree.delete.error.copyRaw"),
                copy_sanitized_label: t("instanceShell.worktree.delete.error.copySanitized"),
            }
        });
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, close_delete),
        )
        .key(DELETE_CLOSE_KEY);
        let confirm_disabled = dialog.submitting
            || dialog.target_gone
            || !trees.iter().any(|tree| tree.slug == target);
        return Some(theme::delete_dialog(
            t("instanceShell.worktree.delete.action"),
            t("instanceShell.worktree.delete.description"),
            &target_summary,
            &options,
            dialog.can_force && !dialog.target_gone,
            dialog.force,
            t("instanceShell.worktree.delete.force"),
            error_view,
            close_control,
            t("alertDialog.actions.cancel"),
            t("instanceShell.worktree.delete.action"),
            confirm_disabled,
            dialog.submitting,
            viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, slug: String, tx: &mut Tx| {
                    if s.current_scope(&scope)
                        && slug != "root"
                        && let Some(d) = s.shell.worktree_dialogs.delete.as_mut()
                        && !d.submitting
                    {
                        d.select_target(slug);
                        tx.instant();
                    }
                }
            },
            {
                let target = target.clone();
                screen::action(&scope, move |s| {
                    if let Some(d) = s.shell.worktree_dialogs.delete.as_mut()
                        && d.can_force
                        && !d.target_gone
                        && !d.submitting
                        && d.selected_slug == target
                    {
                        d.force = !d.force;
                    }
                })
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || copy_delete_error(s, false, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || copy_delete_error(s, true, tx));
            }),
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, close_delete),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || confirm_delete(s, &target, tx));
            }),
        ));
    }

    None
}
