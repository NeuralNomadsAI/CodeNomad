use super::{super::plugins::ADD_TRIGGER, PluginsPanel};
use crate::{State, screen, strings::t};
use codenomad_client::{
    plugins::{RemovalTarget, RuntimeSource},
    settings::integrations::IntegrationView,
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    action_menu, attachment, git_panel,
    missions::BOOK_OPEN,
    status_panel::{self, PluginMenuTrigger},
};

pub(super) struct Actions<'a> {
    pub package: Option<&'a RuntimeSource>,
    pub removals: &'a [RemovalTarget],
    pub docs: Option<&'a str>,
    pub connection: Option<&'a str>,
    pub host: Option<&'a IntegrationView>,
    pub refresh: bool,
}

enum Command {
    Docs(String),
    Host(Box<IntegrationView>),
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
                if !matches!(command, Command::Remove(_) | Command::Host(_)) {
                    tx.return_focus(focus.clone(), tx.focus_visible());
                }
                match &command {
                    Command::Docs(url) => {
                        let _ = tx.open_url(url);
                    }
                    Command::Host(entry) => {
                        s.status_services
                            .plugins
                            .request_host_install(entry, focus.clone(), tx)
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
    if let Some((entry, label)) = actions
        .host
        .and_then(|entry| panel.host_action(entry).map(|key| (entry, t(key))))
    {
        let mut item = action(
            &format!("plugin-host-{key}"),
            label,
            &status_panel::PLUGIN_APP_WINDOW,
            locked || package_busy,
            Command::Host(Box::new(entry.clone())),
        );
        item.description = Some(t("integrations.installHost.machine").to_owned());
        items.push(item);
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
    let mut seen_removals = std::collections::HashSet::new();
    for (idx, removal) in actions.removals.iter().enumerate() {
        let label = t("instanceServiceStatus.plugins.sources.remove")
            .replace("{scope}", t(removal.scope.i18n_key()));
        let base_key = format!(
            "plugin-remove-{}-{}",
            removal.scope.as_str(),
            removal.target
        );
        let item_key = if seen_removals.insert((removal.scope, removal.target.as_str())) {
            base_key
        } else {
            let suffix = removal.entry_index.unwrap_or(idx as u64);
            format!("{base_key}#{suffix}")
        };
        items.push(action(
            &item_key,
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
    popup(
        s,
        key,
        trigger_key,
        &label,
        PluginMenuTrigger::Row,
        package_busy || !panel.online,
        actions.connection,
        items,
    )
}

pub(super) fn add_button(s: &State, panel: &PluginsPanel, locked: bool) -> El {
    let items = vec![
        status_panel::plugin_action(
            "plugins-add-integration",
            t("integrations.add"),
            &status_panel::PLUGIN_BLOCKS,
            !panel.catalog_supported(),
            screen::action_tx(&s.input_scope, |s, tx| {
                s.status_services.plugins.open_catalog(tx);
            }),
        ),
        status_panel::plugin_action(
            "plugins-add-plugin",
            t("instanceServiceStatus.plugins.sources.addPlugin"),
            &status_panel::PLUGIN_PACKAGE,
            locked,
            screen::action_tx(&s.input_scope, |s, tx| {
                let panel = &mut s.status_services.plugins;
                panel.open_overflow_key = None;
                if panel.mutations_locked() {
                    return;
                }
                if !panel.add_open {
                    panel.open_add();
                }
                tx.focus("plugins-add-spec", tx.focus_visible());
            }),
        ),
    ];
    popup(
        s,
        "add",
        ADD_TRIGGER.to_owned(),
        t("instanceServiceStatus.plugins.sources.add"),
        PluginMenuTrigger::Add,
        !panel.online,
        None,
        items,
    )
}

#[allow(clippy::too_many_arguments)]
fn popup(
    s: &State,
    key: &str,
    trigger_key: String,
    label: &str,
    kind: PluginMenuTrigger,
    disabled: bool,
    connection: Option<&str>,
    items: Vec<action_menu::Item<State>>,
) -> El {
    let close_focus = trigger_key.clone();
    let owned_key = key.to_owned();
    let scope = s.input_scope.clone();
    status_panel::plugin_actions(
        format!("plugin-menu-{key}-menu"),
        &trigger_key,
        label,
        kind,
        s.status_services.plugins.open_overflow_key.as_deref() == Some(key),
        disabled,
        s.shell.touch(),
        connection,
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
            if s.status_services.plugins.open_overflow_key.take().is_some() {
                tx.return_focus(close_focus.clone(), tx.focus_visible());
            }
        }),
    )
}
