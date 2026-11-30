use super::PluginsPanel;
use crate::{State, screen, strings::t};
use codenomad_client::plugins::{RemovalTarget, RuntimeSource};
use rune::{El, Tx};
use rune_theme_codenomad::{attachment, git_panel, missions::BOOK_OPEN, status_panel};

pub(super) struct Actions<'a> {
    pub package: Option<&'a RuntimeSource>,
    pub removals: &'a [RemovalTarget],
    pub docs: Option<&'a str>,
    pub connection: Option<&'a str>,
    pub refresh: bool,
}

enum Command {
    Docs(String),
    Package { target: String, update: bool },
    Remove(RemovalTarget),
    Refresh,
}

pub(super) fn button(
    s: &State,
    panel: &PluginsPanel,
    key: &str,
    name: &str,
    actions: Actions<'_>,
    locked: bool,
) -> El {
    let trigger_key = format!("plugin-actions-{key}");
    let package_busy = matches!(actions.package, Some(RuntimeSource::Package { target, updating, .. })
        if *updating || panel.package_busy(target));
    let open = panel.open_overflow_key.as_deref() == Some(key);
    let label = t("instanceServiceStatus.plugins.sources.actions").replace("{name}", name);
    let mut items = Vec::new();
    let action = |key: &str, label: &str, icon, disabled, command: Command| {
        let focus = trigger_key.clone();
        status_panel::plugin_action(
            key,
            label,
            icon,
            disabled,
            screen::action_tx(&s.input_scope, move |s, tx| {
                s.status_services.plugins.open_overflow_key = None;
                if !matches!(command, Command::Remove(_)) {
                    tx.return_focus(focus.clone(), tx.focus_visible());
                }
                match &command {
                    Command::Docs(url) => {
                        let _ = tx.open_url(url);
                    }
                    Command::Package { target, update } => {
                        let wake = s.wake.clone();
                        s.status_services
                            .plugins
                            .run_package(target.clone(), *update, &wake);
                    }
                    Command::Refresh => s.status_services.plugins.request_refresh(),
                    Command::Remove(removal) => s.status_services.plugins.request_remove_confirm(
                        removal.clone(),
                        focus.clone(),
                        tx,
                    ),
                }
            }),
        )
    };
    if let Some(url) = actions.docs {
        items.push(action(
            &format!("plugin-docs-{key}"),
            t("integrations.docs"),
            &BOOK_OPEN,
            false,
            Command::Docs(url.to_owned()),
        ));
    }
    if let Some(RuntimeSource::Package {
        target, outdated, ..
    }) = actions.package
    {
        let label = t(if *outdated {
            "settings.pluginPackages.update"
        } else {
            "settings.pluginPackages.check"
        })
        .replace("{target}", target);
        let busy = locked || package_busy || panel.package_unconfirmed(target);
        let mut item = action(
            &format!("plugin-pkg-{target}"),
            &label,
            if *outdated {
                &attachment::DOWNLOAD
            } else {
                &git_panel::REFRESH_CW
            },
            busy,
            Command::Package {
                target: target.clone(),
                update: *outdated,
            },
        );
        item.description = Some(t("settings.pluginPackages.shared").to_owned());
        items.push(item);
    }
    for removal in actions.removals {
        let label = t("instanceServiceStatus.plugins.sources.remove")
            .replace("{scope}", t(removal.scope.i18n_key()));
        items.push(action(
            &format!(
                "plugin-remove-{}-{}",
                removal.scope.as_str(),
                removal.target
            ),
            &label,
            &status_panel::TRASH_2,
            locked || package_busy,
            Command::Remove(removal.clone()),
        ));
    }
    if actions.refresh {
        items.push(action(
            &format!("plugin-src-refresh-{key}"),
            t("instanceServiceStatus.plugins.refresh"),
            &git_panel::REFRESH_CW,
            !panel.online || panel.write_active || package_busy,
            Command::Refresh,
        ));
    }
    let close_focus = trigger_key.clone();
    let owned_key = key.to_owned();
    let scope = s.input_scope.clone();
    status_panel::plugin_actions(
        format!("plugin-menu-{key}-menu"),
        &trigger_key,
        &label,
        open,
        package_busy && actions.docs.is_none(),
        s.shell.touch(),
        actions.connection,
        items,
        move |s: &mut State, toggle, _| {
            if !s.current_scope(&scope) {
                return false;
            }
            let selected = &mut s.status_services.plugins.open_overflow_key;
            if toggle && selected.as_deref() == Some(owned_key.as_str()) {
                *selected = None;
                false
            } else {
                *selected = Some(owned_key.clone());
                true
            }
        },
        screen::action_tx(&s.input_scope, move |s: &mut State, tx: &mut Tx| {
            s.status_services.plugins.open_overflow_key = None;
            tx.return_focus(close_focus.clone(), tx.focus_visible());
        }),
    )
}
