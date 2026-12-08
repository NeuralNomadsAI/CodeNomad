use super::{Ui, basename};
use crate::{State, git, launcher, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::git_panel as theme;

fn format_choice_label(ui: &Ui, tree: &codenomad_client::git::Worktree) -> String {
    let name = basename(&tree.directory);
    if ui.repository() == git::Repository::Git {
        format!(
            "{name} · {}",
            tree.branch
                .as_deref()
                .unwrap_or_else(|| t("gitPanel.detached"))
        )
    } else {
        name.into()
    }
}

fn choices(ui: &Ui) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    ui.inventory
        .iter()
        .flat_map(|list| &list.trees)
        .filter(|tree| !tree.missing)
        .map(|tree| {
            let mut label = format_choice_label(ui, tree);
            while !seen.insert(label.clone()) {
                label.push_str(" · ");
                label.push_str(&tree.slug);
            }
            (label, tree.slug.clone())
        })
        .collect()
}

pub(super) fn browse(ui: &Ui, width: f32, overlay: &mut Vec<El>) -> El {
    let (choices, labels, current, has_any) = if ui.picker {
        let mut choices = choices(ui);
        if ui.slug == "root"
            && !choices.iter().any(|(_, slug)| slug == &ui.slug)
            && let Some(directory) = ui.root.as_deref()
        {
            choices.insert(0, (basename(directory).into(), ui.slug.clone()));
        }
        let labels: Vec<_> = choices.iter().map(|(label, _)| label.clone()).collect();
        let current = choices
            .iter()
            .find(|(_, slug)| slug == &ui.slug)
            .map(|(label, _)| label.clone());
        let has_any = !labels.is_empty();
        (choices, labels, current, has_any)
    } else {
        let current = ui
            .inventory
            .as_ref()
            .and_then(|list| {
                list.trees
                    .iter()
                    .find(|tree| !tree.missing && tree.slug == ui.slug)
                    .map(|tree| format_choice_label(ui, tree))
            })
            .or_else(|| {
                (ui.slug == "root")
                    .then(|| ui.root.as_deref().map(|dir| basename(dir).to_owned()))
                    .flatten()
            });
        let has_any = ui
            .inventory
            .as_ref()
            .is_some_and(|list| list.trees.iter().any(|tree| !tree.missing))
            || current.is_some();
        let labels = if has_any {
            current.iter().cloned().collect()
        } else {
            Vec::new()
        };
        (Vec::new(), labels, current, has_any)
    };
    let local_scope = ui.scope.clone();
    let close_scope = local_scope.clone();
    let select = move |s: &mut State, label: &str, tx: &mut Tx| {
        if !s
            .git
            .owner
            .as_ref()
            .is_some_and(|ui| std::rc::Rc::ptr_eq(&local_scope, &ui.scope))
        {
            return;
        }
        let had_preview = git::has_preview(s);
        if let Some(ui) = &mut s.git.owner {
            ui.picker = false;
            if let Some((_, slug)) = choices.iter().find(|(v, _)| v == label) {
                ui.select_tree(slug.clone());
            }
        }
        git::binding::sync_files(s);
        git::restore_reading_if_closed(s, had_preview, tx);
    };
    theme::worktree_picker(
        &labels,
        current.as_deref(),
        t("gitPanel.worktree"),
        ui.tree().map(|tree| tree.directory.as_str()),
        width,
        ui.picker,
        !has_any || !ui.online,
        {
            let scope = ui.scope.clone();
            move |s: &mut State| {
                if let Some(ui) = &mut s.git.owner
                    && std::rc::Rc::ptr_eq(&scope, &ui.scope)
                {
                    ui.toggle_browse_picker();
                }
            }
        },
        move |s: &mut State| {
            if let Some(ui) = &mut s.git.owner
                && std::rc::Rc::ptr_eq(&close_scope, &ui.scope)
            {
                ui.picker = false;
            }
        },
        select,
        overlay,
    )
}

fn normalize_worktree_path(value: &str) -> String {
    let mut out = value.replace('\\', "/");
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

pub(crate) fn relative_worktree_path(root: &str, target: &str) -> String {
    let normalized_root = normalize_worktree_path(root);
    let normalized_target = normalize_worktree_path(target);
    if normalized_root.is_empty() || normalized_target.is_empty() {
        return normalized_target;
    }
    let case_insensitive = normalized_root
        .split('/')
        .find(|s| !s.is_empty())
        .is_some_and(|s| s.ends_with(':'));
    let eq_part = |a: &str, b: &str| {
        if case_insensitive {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    if eq_part(&normalized_root, &normalized_target) {
        return ".".to_owned();
    }
    let root_parts: Vec<&str> = normalized_root
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let target_parts: Vec<&str> = normalized_target
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if case_insensitive
        && root_parts
            .first()
            .zip(target_parts.first())
            .is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b))
    {
        return normalized_target;
    }
    let mut common = 0usize;
    while common < root_parts.len()
        && common < target_parts.len()
        && eq_part(root_parts[common], target_parts[common])
    {
        common += 1;
    }
    if common == 0 {
        return normalized_target;
    }
    let mut rel: Vec<&str> = vec![".."; root_parts.len() - common];
    rel.extend_from_slice(&target_parts[common..]);
    if rel.is_empty() {
        ".".to_owned()
    } else {
        rel.join("/")
    }
}

pub(crate) fn session_worktree(s: &State, overlays: &mut Vec<El>) -> El {
    let Some(ui) = s.git.owner.as_ref().filter(|ui| {
        ui.repository() == git::Repository::Git
            && crate::workspace::active_session(s) == Some(ui.backend.session.as_str())
    }) else {
        return rune::el();
    };
    let enabled = git::can_open_worktree_menu(s);
    let can_place = git::can_place(s);
    let open = enabled && ui.placement_picker.is_some();
    let toggle_scope = s.input_scope.clone();
    let close_scope = toggle_scope.clone();
    let choose_scope = toggle_scope.clone();
    if rune_theme_codenomad::composer::in_worktree_bar() {
        let workspace_label = t("sessionList.worktree.workspace");
        let can_create = crate::shell::worktree_dialogs::can_create(s);
        let can_delete = crate::shell::worktree_dialogs::can_delete_tree(s);
        let mut owned_current_label: Option<String> = None;
        let fallback_entries: Vec<(String, String, String, String, bool, bool)> = if open {
            let repo_root = ui
                .inventory
                .as_ref()
                .and_then(|list| {
                    list.trees
                        .iter()
                        .find(|tree| tree.slug == "root")
                        .map(|tree| tree.directory.as_str())
                })
                .or(ui.root.as_deref())
                .unwrap_or("");
            let mut owned_entries: Vec<(String, String, String, String, String, bool, bool)> = ui
                .inventory
                .iter()
                .flat_map(|list| list.trees.iter().map(move |tree| (list, tree)))
                .filter(|(_, tree)| !tree.missing)
                .map(|(list, tree)| {
                    let label = if tree.slug == "root" {
                        workspace_label.to_owned()
                    } else {
                        tree.label
                            .as_deref()
                            .or(tree.branch.as_deref())
                            .filter(|v| !v.trim().is_empty())
                            .unwrap_or(&tree.slug)
                            .to_owned()
                    };
                    let sort_key = label.to_lowercase();
                    let display_path = relative_worktree_path(repo_root, &tree.directory);
                    let selected = tree.slug == ui.session_slug;
                    let removable = tree.slug != "root"
                        && can_delete
                        && !list.non_removable.contains(&tree.slug);
                    (
                        tree.slug.clone(),
                        label,
                        sort_key,
                        tree.directory.clone(),
                        display_path,
                        selected,
                        removable,
                    )
                })
                .collect();
            owned_entries.sort_by(|a, b| {
                let a_root = a.0 == "root";
                let b_root = b.0 == "root";
                b_root
                    .cmp(&a_root)
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.0.cmp(&b.0))
            });
            if owned_entries.is_empty() {
                let mut items: Vec<_> = ui
                    .placement_picker
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(label, slug)| {
                        let selected = slug == ui.session_slug;
                        let removable = slug != "root" && can_delete;
                        let display = if slug == "root" {
                            workspace_label.to_owned()
                        } else {
                            label
                        };
                        let sort_key = display.to_lowercase();
                        (
                            slug,
                            display,
                            sort_key,
                            String::new(),
                            String::new(),
                            selected,
                            removable,
                        )
                    })
                    .collect();
                items.sort_by(|a, b| {
                    let a_root = a.0 == "root";
                    let b_root = b.0 == "root";
                    b_root
                        .cmp(&a_root)
                        .then_with(|| a.2.cmp(&b.2))
                        .then_with(|| a.0.cmp(&b.0))
                });
                items
                    .into_iter()
                    .map(|(slug, display, _, dir, path, sel, rem)| {
                        (slug, display, dir, path, sel, rem)
                    })
                    .collect()
            } else {
                owned_entries
                    .into_iter()
                    .map(|(slug, display, _, dir, path, sel, rem)| {
                        (slug, display, dir, path, sel, rem)
                    })
                    .collect()
            }
        } else {
            owned_current_label = ui.inventory.as_ref().and_then(|list| {
                list.trees
                    .iter()
                    .find(|tree| !tree.missing && tree.slug == ui.session_slug)
                    .map(|tree| {
                        if tree.slug == "root" {
                            workspace_label.to_owned()
                        } else {
                            tree.label
                                .as_deref()
                                .or(tree.branch.as_deref())
                                .filter(|v| !v.trim().is_empty())
                                .unwrap_or(&tree.slug)
                                .to_owned()
                        }
                    })
            });
            Vec::new()
        };
        let entries: Vec<theme::WorktreeMenuEntry<'_>> = fallback_entries
            .iter()
            .map(
                |(slug, label, directory, display_path, selected, removable)| {
                    theme::WorktreeMenuEntry {
                        slug,
                        label,
                        directory,
                        display_path,
                        selected: *selected,
                        removable: *removable,
                        selectable: *selected || can_place,
                    }
                },
            )
            .collect();
        let current_label = if open {
            fallback_entries
                .iter()
                .find(|(slug, _, _, _, _, _)| slug == &ui.session_slug)
                .map(|(_, label, _, _, _, _)| label.as_str())
        } else {
            owned_current_label.as_deref()
        };
        let create_scope = toggle_scope.clone();
        let copy_scope = toggle_scope.clone();
        let open_scope = toggle_scope.clone();
        let delete_scope = toggle_scope.clone();
        return theme::session_worktree_bar(
            theme::WorktreeMenuProps {
                entries: &entries,
                current_label,
                unavailable: t("instanceShell.worktree.unavailable"),
                create_label: t("instanceShell.worktree.create"),
                create_description: t("instanceShell.worktree.create.fromCurrentBranch"),
                create_disabled: !can_create,
                copy_label: t("instanceShell.filesShell.actions.copyPath"),
                open_in_file_manager_label: t("instanceShell.worktree.openInFileManager.action"),
                can_open_in_file_manager: crate::shell::workspace_open::can_open_worktree(s),
                delete_label: t("instanceShell.worktree.delete.action"),
                viewport_width: s.shell.width(),
                open,
                disabled: !enabled,
            },
            move |s: &mut State| {
                if s.current_scope(&toggle_scope)
                    && git::can_open_worktree_menu(s)
                    && let Some(ui) = &mut s.git.owner
                {
                    if ui.placement_picker.take().is_none() {
                        ui.placement_picker = Some(choices(ui));
                        ui.dirty(&[git::Lane::Worktrees]);
                        ui.demand();
                    }
                }
            },
            move |s: &mut State| {
                if s.current_scope(&close_scope)
                    && let Some(ui) = &mut s.git.owner
                {
                    ui.placement_picker = None;
                }
            },
            move |s: &mut State, slug: String, _tx: &mut Tx| {
                if !s.current_scope(&choose_scope) {
                    return;
                }
                let current = s.git.owner.as_mut().map(|ui| {
                    ui.placement_picker = None;
                    ui.session_slug.clone()
                });
                if current.as_deref() != Some(slug.as_str()) && git::can_place(s) {
                    launcher::place(s, slug);
                }
            },
            move |s: &mut State, tx: &mut Tx| {
                if !s.current_scope(&create_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let _ = crate::shell::worktree_dialogs::open_create(
                    s,
                    Some(rune_theme_codenomad::composer::WORKTREE_TRIGGER.to_owned()),
                    tx,
                );
            },
            move |s: &mut State, dir: String, tx: &mut Tx| {
                if !s.current_scope(&copy_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                crate::shell::workspace_open::copy_path(s, &dir, tx);
            },
            move |s: &mut State, slug: String, dir: String, _tx: &mut Tx| {
                if !s.current_scope(&open_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let _ = crate::shell::workspace_open::open_worktree_folder(s, slug, dir);
            },
            move |s: &mut State, slug: String, tx: &mut Tx| {
                if !s.current_scope(&delete_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let _ = crate::shell::worktree_dialogs::open_delete(
                    s,
                    slug,
                    Some(rune_theme_codenomad::composer::WORKTREE_TRIGGER.to_owned()),
                    tx,
                );
            },
            overlays,
        )
        .unwrap_or_else(rune::el);
    }

    let (labels, selected) = if open {
        let entries = if ui.inventory.is_some() {
            choices(ui)
        } else {
            ui.placement_picker.clone().unwrap_or_default()
        };
        let labels: Vec<_> = entries.iter().map(|(label, _)| label.clone()).collect();
        let selected = entries
            .iter()
            .find(|(_, slug)| slug == &ui.session_slug)
            .map(|(label, _)| label.clone());
        (labels, selected)
    } else {
        let selected = ui.inventory.as_ref().and_then(|list| {
            list.trees
                .iter()
                .find(|tree| !tree.missing && tree.slug == ui.session_slug)
                .map(|tree| format_choice_label(ui, tree))
        });
        let labels = selected.iter().cloned().collect();
        (labels, selected)
    };
    let name = t("sessionList.sort.worktree");
    theme::session_worktree_picker(
        &labels,
        selected.as_deref(),
        name,
        t("instanceShell.worktree.unavailable"),
        open,
        !enabled,
        move |s: &mut State| {
            if s.current_scope(&toggle_scope)
                && git::can_open_worktree_menu(s)
                && let Some(ui) = &mut s.git.owner
            {
                if ui.placement_picker.take().is_none() {
                    ui.placement_picker = Some(choices(ui));
                    ui.dirty(&[git::Lane::Worktrees]);
                    ui.demand();
                }
            }
        },
        move |s: &mut State| {
            if s.current_scope(&close_scope)
                && let Some(ui) = &mut s.git.owner
            {
                ui.placement_picker = None;
            }
        },
        move |s: &mut State, label, tx: &mut Tx| {
            if !s.current_scope(&choose_scope) || !git::can_place(s) {
                return;
            }
            let chosen = s.git.owner.as_mut().and_then(|ui| {
                let current = ui.session_slug.clone();
                let snapshot = ui.placement_picker.take();
                let list = if ui.inventory.is_some() {
                    choices(ui)
                } else {
                    snapshot.unwrap_or_default()
                };
                list.into_iter()
                    .find(|(name, _)| name == label)
                    .map(|(_, slug)| slug)
                    .filter(|slug| *slug != current)
            });
            if let Some(slug) = chosen {
                launcher::place(s, slug);
            }
            tx.instant();
        },
        overlays,
    )
}
