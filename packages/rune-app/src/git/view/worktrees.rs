use super::{Ui, basename};
use crate::{State, git, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::git_panel as theme;

fn request_place(s: &mut State, target: String) {
    if !git::can_place(s) || !git::placeable(s, &target) {
        return;
    }
    let Some(id) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.active_session())
        .map(str::to_owned)
    else {
        return;
    };
    let Some(current) = git::placement(s).map(str::to_owned) else {
        return;
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.start_place(id, current, target);
    }
}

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

fn cached_choices(ui: &Ui) -> std::cell::Ref<'_, git::CachedChoices> {
    let repository = ui.repository();
    let detached = t("gitPanel.detached");
    let (trees_ptr, trees_len) = ui.inventory.as_ref().map_or((0, 0), |list| {
        (list.trees.as_ptr() as usize, list.trees.len())
    });
    let hit = ui.choices_cache.borrow().as_ref().is_some_and(|cached| {
        cached.revision == ui.inventory_revision
            && cached.repository == repository
            && cached.trees_ptr == trees_ptr
            && cached.trees_len == trees_len
            && cached.detached == detached
    });
    if !hit {
        let choices = choices(ui);
        let labels = choices.iter().map(|(label, _)| label.clone()).collect();
        *ui.choices_cache.borrow_mut() = Some(git::CachedChoices {
            revision: ui.inventory_revision,
            repository,
            detached: detached.to_owned(),
            trees_ptr,
            trees_len,
            choices,
            labels,
        });
    }
    std::cell::Ref::map(ui.choices_cache.borrow(), |slot| {
        slot.as_ref().expect("choices_cache populated above")
    })
}

pub(in crate::git) fn browse(ui: &Ui, width: f32, overlay: &mut Vec<El>) -> El {
    let cached = cached_choices(ui);
    let root_fallback = (ui.slug == "root"
        && !cached.choices.iter().any(|(_, slug)| slug == "root"))
    .then(|| ui.root.as_deref().map(|dir| basename(dir).to_owned()))
    .flatten();
    let fallback_labels: Vec<String>;
    let labels: &[String] = if let Some(ref root_name) = root_fallback {
        let mut combined = Vec::with_capacity(cached.labels.len() + 1);
        combined.push(root_name.clone());
        combined.extend(cached.labels.iter().cloned());
        fallback_labels = combined;
        &fallback_labels
    } else {
        &cached.labels
    };
    let current = cached
        .choices
        .iter()
        .find(|(_, slug)| slug == &ui.slug)
        .map(|(label, _)| label.as_str())
        .or(root_fallback.as_deref());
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
            let slug = {
                let cached = cached_choices(ui);
                cached
                    .choices
                    .iter()
                    .find(|(v, _)| v == label)
                    .map(|(_, slug)| slug.clone())
                    .or_else(|| {
                        (ui.slug == "root"
                            && ui.root.as_deref().is_some_and(|dir| basename(dir) == label))
                        .then(|| "root".to_owned())
                    })
            };
            if let Some(slug) = slug {
                ui.select_tree(slug);
            }
        }
        git::binding::sync_files(s);
        git::restore_reading_if_closed(s, had_preview, tx);
    };
    theme::worktree_picker(
        labels,
        current,
        t("gitPanel.worktree"),
        ui.tree().map(|tree| tree.directory.as_str()),
        width,
        ui.picker,
        labels.is_empty() || !ui.online,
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
            && s.workspace.as_ref().and_then(|ui| ui.active_session())
                == Some(ui.backend.session.as_str())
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
        let can_create = s.shell.worktree_dialogs.can_create(s);
        let can_delete = s.shell.worktree_dialogs.can_delete_tree(s);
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
                can_open_in_file_manager: s.workspace_open.can_open_worktree(s),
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
                    request_place(s, slug);
                }
            },
            move |s: &mut State, tx: &mut Tx| {
                if !s.current_scope(&create_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let open_create = s.git.hooks.open_worktree_create;
                let _ = open_create(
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
                s.workspace_open.copy_path(&dir, &s.wake, tx);
            },
            move |s: &mut State, slug: String, dir: String, _tx: &mut Tx| {
                if !s.current_scope(&open_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let open_folder = s.git.hooks.open_worktree_folder;
                let _ = open_folder(s, slug, dir);
            },
            move |s: &mut State, slug: String, tx: &mut Tx| {
                if !s.current_scope(&delete_scope) {
                    return;
                }
                if let Some(ui) = &mut s.git.owner {
                    ui.placement_picker = None;
                }
                let open_delete = s.git.hooks.open_worktree_delete;
                let _ = open_delete(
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

    let cached_ref;
    let fallback_labels: Vec<String>;
    let fallback_selected: Option<String>;
    let (labels, selected): (&[String], Option<&str>) = if ui.inventory.is_some() {
        cached_ref = cached_choices(ui);
        let selected = cached_ref
            .choices
            .iter()
            .find(|(_, slug)| slug == &ui.session_slug)
            .map(|(label, _)| label.as_str());
        (&cached_ref.labels, selected)
    } else if open {
        let entries = ui.placement_picker.as_deref().unwrap_or(&[]);
        fallback_labels = entries.iter().map(|(label, _)| label.clone()).collect();
        fallback_selected = entries
            .iter()
            .find(|(_, slug)| slug == &ui.session_slug)
            .map(|(label, _)| label.clone());
        (&fallback_labels, fallback_selected.as_deref())
    } else {
        fallback_labels = Vec::new();
        (&fallback_labels, None)
    };
    let name = t("sessionList.sort.worktree");
    theme::session_worktree_picker(
        labels,
        selected,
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
                    let initial = cached_choices(ui).choices.clone();
                    ui.placement_picker = Some(initial);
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
                if ui.inventory.is_some() {
                    cached_choices(ui)
                        .choices
                        .iter()
                        .find(|(name, _)| name == label)
                        .map(|(_, slug)| slug.clone())
                        .filter(|slug| *slug != current)
                } else {
                    snapshot
                        .unwrap_or_default()
                        .into_iter()
                        .find(|(name, _)| name == label)
                        .map(|(_, slug)| slug)
                        .filter(|slug| *slug != current)
                }
            });
            if let Some(slug) = chosen {
                request_place(s, slug);
            }
            tx.instant();
        },
        overlays,
    )
}
