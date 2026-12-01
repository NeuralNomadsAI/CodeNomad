use super::{State, Tab, busy, close, close_blocked, new_tab, select};
use crate::strings;
use rune::El;

fn fallback_status(
    entry: &super::Entry,
    clock: f64,
    keep_unseen: bool,
) -> Option<rune_theme_codenomad::tabs::Status> {
    if entry.idle_markers.any_needs_input() {
        Some(rune_theme_codenomad::tabs::Status::Permission)
    } else if entry.idle_markers.any_working() {
        Some(rune_theme_codenomad::tabs::Status::Working)
    } else {
        entry
            .idle_markers
            .tab_idle_visible(clock, keep_unseen)
            .then_some(rune_theme_codenomad::tabs::Status::Idle)
    }
}

/// Match Solid `getPathBasename` (`packages/ui/src/lib/instance-label.ts`).
fn path_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path;
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(path)
}

pub fn strip(s: &State, touch: bool, skip_tab: bool) -> El {
    let Some(ui) = &s.workspace else {
        return rune::el();
    };
    let conn = s.screen.launcher().and_then(|l| l.connection.as_ref());
    let sidecars = ui
        .entries
        .iter()
        .any(|e| matches!(e.saved, Tab::SideCar(_)))
        .then(|| crate::settings::sidecars_snapshot(s));
    let titles: Vec<(String, Option<&str>, bool, bool)> = ui
        .entries
        .iter()
        .map(|e| match &e.saved {
            Tab::Blank => (strings::t("newTab.title").to_owned(), None, true, false),
            Tab::SideCar(id) => {
                let name = sidecars
                    .as_ref()
                    .and_then(|sidecars| sidecars.iter().find(|sidecar| sidecar.id == *id))
                    .map_or_else(
                        || strings::t("settings.nav.sidecars").to_owned(),
                        |sidecar| sidecar.name.clone(),
                    );
                (name, Some(id.as_str()), false, false)
            }
            Tab::Workspace(w) => {
                let is_temp = w.temporary || e.project.as_ref().is_some_and(|p| p.temporary);
                let label = w
                    .project_name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let pid = e
                            .project
                            .as_ref()
                            .map(|p| p.id.as_str())
                            .or(w.workspace_id.as_deref())?;
                        conn?.client.workspace_name(pid)
                    })
                    .unwrap_or_else(|| {
                        if is_temp {
                            crate::shell::temporary::base_name()
                        } else {
                            path_basename(w.folder.as_str()).to_owned()
                        }
                    });
                (label, Some(w.folder.as_str()), false, is_temp)
            }
        })
        .collect();
    let keep_unseen = crate::settings::keep_unseen_subagent_idle_status(s);
    let tabs: Vec<_> = ui
        .entries
        .iter()
        .zip(&titles)
        .enumerate()
        .map(|(index, (entry, (title, help, blank, temporary)))| {
            rune_theme_codenomad::tabs::ProjectTab {
                id: &entry.key,
                title: title.as_str(),
                help: *help,
                blank: *blank,
                status: if index == ui.active && !s.screen.is_launcher() {
                    if entry.idle_markers.any_needs_input() {
                        Some(rune_theme_codenomad::tabs::Status::Permission)
                    } else {
                        super::super::cache::status(&s.phase, s.agent.as_ref())
                            .or_else(|| fallback_status(entry, ui.clock, keep_unseen))
                    }
                } else if let Some(cache) = &entry.cache {
                    if entry.idle_markers.any_needs_input() {
                        Some(rune_theme_codenomad::tabs::Status::Permission)
                    } else {
                        cache
                            .status()
                            .or_else(|| fallback_status(entry, ui.clock, keep_unseen))
                    }
                } else if entry.project.is_none() && matches!(entry.saved, Tab::Workspace(_)) {
                    Some(rune_theme_codenomad::tabs::Status::Unavailable)
                } else {
                    fallback_status(entry, ui.clock, keep_unseen)
                },
                closable: !busy(s) && !close_blocked(s, index),
                temporary: *temporary,
            }
        })
        .collect();
    let actions = crate::settings::entries(touch, skip_tab)
        .into_iter()
        .chain(std::iter::once(crate::shell::notifications::history_entry(
            s, touch, skip_tab,
        )))
        .chain(crate::shell::remote_control_entry(s, touch, skip_tab));
    let search_visible = crate::timeline::search::available(s);
    let (new_shadowed, close_shadowed): (&[&str], &[&str]) =
        if !crate::shell::launcher_replaces_project(s)
            && s.screen.launcher().is_some_and(|l| l.project.is_some())
        {
            if search_visible {
                (
                    &["session-search", "session-new"],
                    &["session-search", "session-new", "new-instance"],
                )
            } else {
                (&["session-new"], &["session-new", "new-instance"])
            }
        } else {
            (&[], &["new-instance"])
        };
    let new_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTabs.new.title"),
        "new-instance",
        new_shadowed,
    );
    let active_close_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTab.actions.close.ariaLabel"),
        "close-instance",
        close_shadowed,
    );
    let interaction = rune_theme_codenomad::tabs::StripInteraction {
        state: &s.shell.tab_strip,
        state_mut: |s: &mut State| &mut s.shell.tab_strip,
        wake: Some(s.wake.clone()),
        can_reorder: !touch && !busy(s) && ui.entries.len() > 1,
        on_move: std::rc::Rc::new(|s: &mut State, tab_id, target_id, after, tx| {
            super::tabs::move_tab(s, tab_id, target_id, after, tx);
        }),
    };
    rune_theme_codenomad::tabs::strip_interactive(
        touch,
        strings::locale(),
        &tabs,
        ui.entries.get(ui.active).map(|e| e.key.as_str()),
        &new_help,
        &active_close_help,
        skip_tab,
        interaction,
        select,
        close,
        new_tab,
        actions,
    )
}

#[cfg(test)]
mod tests {
    use super::path_basename;

    #[test]
    fn path_basename_matches_solid_instance_label_across_platforms() {
        assert_eq!(
            path_basename(r"D:\cn-cargo\android-native\serve-profile\synthetic"),
            "synthetic"
        );
        assert_eq!(
            path_basename(r"D:\cn-cargo\android-native\serve-profile\synthetic\"),
            "synthetic"
        );
        assert_eq!(path_basename("/home/user/workspace/"), "workspace");
        assert_eq!(path_basename(r"\\server\share\repo"), "repo");
        assert_eq!(path_basename("/"), "/");
    }
}
