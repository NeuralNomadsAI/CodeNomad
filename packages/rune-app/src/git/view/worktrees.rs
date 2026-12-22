use super::{Ui, basename};
use crate::{State, git, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{git_panel as theme, select::SelectOption};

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
        *ui.choices_cache.borrow_mut() = Some(git::CachedChoices {
            revision: ui.inventory_revision,
            repository,
            detached: detached.to_owned(),
            trees_ptr,
            trees_len,
            choices: choices(ui),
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
    let empty = cached.choices.is_empty() && root_fallback.is_none();
    let options = root_fallback
        .as_deref()
        .map(|root_name| SelectOption::new("root", root_name))
        .into_iter()
        .chain(
            cached
                .choices
                .iter()
                .map(|(label, slug)| SelectOption::new(slug, label)),
        );
    let local_scope = ui.scope.clone();
    let close_scope = local_scope.clone();
    let select = move |s: &mut State, slug: &str, tx: &mut Tx| {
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
            ui.select_tree(slug.to_owned());
        }
        git::binding::sync_files(s);
        git::restore_reading_if_closed(s, had_preview, tx);
    };
    theme::worktree_picker(
        options,
        Some(ui.slug.as_str()),
        t("gitPanel.worktree"),
        ui.tree().map(|tree| tree.directory.as_str()),
        width,
        ui.picker,
        empty || !ui.online,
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

pub(super) fn worktree_label(tree: &codenomad_client::git::Worktree) -> &str {
    if tree.slug == "root" {
        t("sessionList.worktree.workspace")
    } else {
        tree.label
            .as_deref()
            .or(tree.branch.as_deref())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&tree.slug)
    }
}

pub(crate) fn session_worktree(
    s: &State,
    bar: &rune_theme_codenomad::composer::WorktreeBarContext,
) -> Option<El> {
    let ui = s.git.owner.as_ref().filter(|ui| {
        ui.repository() == git::Repository::Git
            && s.workspace.as_ref().and_then(|ui| ui.active_session())
                == Some(ui.backend.session.as_str())
    })?;
    let list = ui.inventory.as_ref()?;
    let enabled = git::can_open_worktree_menu(s);
    let open = git::placement_picker_open(s);
    let current_label = list
        .trees
        .iter()
        .find(|tree| !tree.missing && tree.slug == ui.session_slug)
        .map(worktree_label);
    let mut entries = Vec::new();
    let (can_create, can_open_in_file_manager) = if open {
        let can_place = git::can_place(s);
        let can_delete = s.shell.worktree_dialogs.can_delete_tree(s);
        let repo_root = list
            .trees
            .iter()
            .find(|tree| tree.slug == "root")
            .map(|tree| tree.directory.as_str())
            .or(ui.root.as_deref())
            .unwrap_or("");
        entries.extend(list.trees.iter().filter(|tree| !tree.missing).map(|tree| {
            let selected = tree.slug == ui.session_slug;
            theme::WorktreeMenuEntry {
                slug: &tree.slug,
                label: worktree_label(tree),
                directory: &tree.directory,
                display_path: relative_worktree_path(repo_root, &tree.directory),
                selected,
                removable: tree.slug != "root"
                    && can_delete
                    && !list.non_removable.contains(&tree.slug),
                selectable: selected || can_place,
            }
        }));
        entries.sort_by_cached_key(|entry| {
            (entry.slug != "root", entry.label.to_lowercase(), entry.slug)
        });
        (
            s.shell.worktree_dialogs.can_create(s),
            s.workspace_open.can_open_worktree(s),
        )
    } else {
        (false, false)
    };
    let toggle_scope = s.input_scope.clone();
    let close_scope = toggle_scope.clone();
    let choose_scope = toggle_scope.clone();
    let create_scope = toggle_scope.clone();
    let copy_scope = toggle_scope.clone();
    let open_scope = toggle_scope.clone();
    let delete_scope = toggle_scope.clone();
    Some(theme::session_worktree_bar(
        theme::WorktreeMenuProps {
            bar,
            entries: &entries,
            current_label,
            unavailable: t("instanceShell.worktree.unavailable"),
            create_label: t("instanceShell.worktree.create"),
            create_description: t("instanceShell.worktree.create.fromCurrentBranch"),
            create_disabled: !can_create,
            copy_label: t("instanceShell.filesShell.actions.copyPath"),
            open_in_file_manager_label: t("instanceShell.worktree.openInFileManager.action"),
            can_open_in_file_manager,
            delete_label: t("instanceShell.worktree.delete.action"),
            viewport_width: s.shell.width(),
            open,
            disabled: !enabled,
        },
        move |s: &mut State| {
            if !s.current_scope(&toggle_scope) || !git::can_open_worktree_menu(s) {
                return;
            }
            if git::dismiss_placement_picker(s) || git::worktree_menu_blocked(s) {
                return;
            }
            if let Some(ui) = &mut s.git.owner {
                ui.placement_picker = true;
                ui.dirty(&[git::Lane::Worktrees]);
                ui.demand();
            }
        },
        move |s: &mut State| {
            if s.current_scope(&close_scope) {
                git::dismiss_placement_picker(s);
            }
        },
        move |s: &mut State, slug: String, _tx: &mut Tx| {
            if !s.current_scope(&choose_scope) {
                return;
            }
            git::dismiss_placement_picker(s);
            if git::placement(s) != Some(slug.as_str()) && git::can_place(s) {
                request_place(s, slug);
            }
        },
        move |s: &mut State, tx: &mut Tx| {
            if !s.current_scope(&create_scope) {
                return;
            }
            git::dismiss_placement_picker(s);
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
            git::dismiss_placement_picker(s);
            s.workspace_open.copy_path(&dir, &s.wake, tx);
        },
        move |s: &mut State, slug: String, dir: String, _tx: &mut Tx| {
            if !s.current_scope(&open_scope) {
                return;
            }
            git::dismiss_placement_picker(s);
            let open_folder = s.git.hooks.open_worktree_folder;
            let _ = open_folder(s, slug, dir);
        },
        move |s: &mut State, slug: String, tx: &mut Tx| {
            if !s.current_scope(&delete_scope) {
                return;
            }
            git::dismiss_placement_picker(s);
            let open_delete = s.git.hooks.open_worktree_delete;
            let _ = open_delete(
                s,
                slug,
                Some(rune_theme_codenomad::composer::WORKTREE_TRIGGER.to_owned()),
                tx,
            );
        },
    ))
}
