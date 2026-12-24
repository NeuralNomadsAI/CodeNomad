use super::{Manager, PickerId};
use crate::{
    settings::providers::{Catalog, accounts, modal},
    strings::t,
};
use codenomad_client::settings::provider_auth::ListedProvider;
use rune::{El, col};
use rune_theme_codenomad::{Space, layout::Layout, settings as chrome};
use std::collections::BTreeMap;

impl Manager {
    pub(in crate::settings::providers) fn view<S: 'static>(
        catalog: &Catalog,
        available: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Catalog,
    ) -> El {
        let mgr = &catalog.manager;
        let mut body = col().full_width().separate(Space::Sm);
        if mgr.expanded {
            if !available {
                body = body.child(rune_theme_codenomad::feedback::empty_box(t(
                    "settings.providers.empty.noInstance",
                )));
            } else if let Some(vis_pid) = catalog.visibility.provider_id.as_deref()
                && let Some(snap) = &mgr.snapshot
                && let Some(provider) = snap.providers.iter().find(|p| p.id == vis_pid)
            {
                body = body.child(catalog.visibility.view(provider, access));
            } else {
                body = body.child(connect_bar(catalog, layers, access));
                if mgr.flight.is_some() && mgr.snapshot.is_none() {
                    body = body.child(
                        rune_theme_codenomad::loading::card(t("settings.providers.loading"))
                            .key("providers-loading"),
                    );
                } else if !mgr.modal_open()
                    && let Some(retry) = mgr.catalog_retry(access)
                {
                    body = body.child(retry);
                }
                if let Some(snap) = &mgr.snapshot {
                    let configured: Vec<&ListedProvider> = snap
                        .providers
                        .iter()
                        .filter(|p| p.is_configured())
                        .collect();
                    if configured.is_empty() {
                        body = body.child(rune_theme_codenomad::feedback::empty_box(t(
                            "settings.providers.empty.noConfiguredProviders",
                        )));
                    } else {
                        let count = configured.len();
                        for (index, provider) in configured.into_iter().enumerate() {
                            body = body.child(accounts::card(
                                catalog,
                                provider,
                                mgr.location_stale(),
                                index + 1 == count,
                                layers,
                                access,
                            ));
                        }
                    }
                }
                modal::view(catalog, layers, access);
            }
        }
        chrome::card(chrome::disclosure(
            t("settings.providers.models.title"),
            mgr.expanded,
            body,
            move |s: &mut S| access(s).toggle(),
        ))
    }

    pub(in crate::settings::providers) fn catalog_retry<S: 'static>(
        &self,
        access: fn(&mut S) -> &mut Catalog,
    ) -> Option<El> {
        let err = self.load_error.as_ref()?;
        Some(rune_theme_codenomad::feedback::retry_row(
            err.as_str(),
            chrome::secondary_action(
                t("settings.providers.refresh"),
                self.flight.is_some(),
                move |s: &mut S| access(s).manager.request_refresh(),
            )
            .key("providers-refresh"),
        ))
    }
}

fn connect_bar<S: 'static>(
    catalog: &Catalog,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> &mut Catalog,
) -> El {
    let mgr = &catalog.manager;
    let configurable: Vec<(String, String)> = mgr
        .snapshot
        .as_ref()
        .map(|snap| {
            let mut items: Vec<(String, String)> = snap
                .providers
                .iter()
                .filter(|p| p.is_configurable())
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            items.sort_by_cached_key(|(id, _)| id.to_lowercase());
            items
        })
        .unwrap_or_default();

    let selected = mgr
        .selected_provider_id
        .as_deref()
        .and_then(|sel| configurable.iter().find(|(id, _)| id == sel))
        .or_else(|| configurable.first())
        .cloned();

    let raw_names: Vec<String> = configurable.iter().map(|(_, n)| n.clone()).collect();
    let display_names = unique_labels(&raw_names);
    let labels: Vec<&str> = display_names.iter().map(String::as_str).collect();
    let pairs: Vec<(String, String)> = configurable
        .iter()
        .zip(display_names.iter())
        .map(|((id, _), disp)| (id.clone(), disp.clone()))
        .collect();
    let current_name = selected
        .as_ref()
        .and_then(|(sel_id, _)| pairs.iter().find(|(id, _)| id == sel_id))
        .map(|(_, disp)| disp.clone());
    let stale_or_busy = configurable.is_empty()
        || mgr.modal_open()
        || mgr.location_stale()
        || mgr.any_account_busy();
    let connect_id = selected.as_ref().map(|(id, _)| id.clone());
    connect_row(
        "providers",
        &labels,
        current_name.as_deref(),
        stale_or_busy,
        mgr.open_picker == Some(PickerId::ConnectProvider),
        layers,
        move |s: &mut S| access(s).manager.toggle_picker(PickerId::ConnectProvider),
        move |s: &mut S| access(s).manager.close_picker(),
        move |s: &mut S, chosen| {
            let mgr = &mut access(s).manager;
            if mgr.open_picker == Some(PickerId::ConnectProvider) {
                mgr.close_picker();
                if let Some((id, _)) = pairs.iter().find(|(_, disp)| disp == chosen) {
                    mgr.select_configurable_provider(id.clone());
                }
            }
        },
        move |s: &mut S, tx| {
            if let Some(id) = connect_id.clone() {
                access(s).manager.open_connect_modal(
                    id,
                    Some("providers-connect-button".into()),
                    tx,
                );
            }
        },
    )
}

/// The provider picker above a settings group, with its Connect button. `group` prefixes their keys.
#[allow(clippy::too_many_arguments)]
pub(in crate::settings) fn connect_row<S: 'static>(
    group: &str,
    labels: &[&str],
    current: Option<&str>,
    disabled: bool,
    open: bool,
    layers: &mut Vec<El>,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str) + 'static,
    connect: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let select = chrome::full_picker(
        &format!("{group}-connect-select"),
        t("settings.providers.selectProvider"),
        labels,
    )
    .hint(t("settings.providers.selectProvider"))
    .current(current)
    .disabled(disabled)
    .open(open)
    .on_toggle(toggle)
    .on_close(close)
    .on_choose(move |s: &mut S, chosen, _| choose(s, chosen));
    chrome::input_action_row(
        chrome::build_picker(select, layers),
        chrome::primary_action_tx(t("settings.providers.actions.connect"), disabled, connect)
            .key(format!("{group}-connect-button")),
    )
}

pub(in crate::settings::providers) fn unique_labels(raw: &[String]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in raw {
        *counts.entry(item.as_str()).or_insert(0) += 1;
    }
    let mut used: std::collections::HashSet<String> = counts
        .iter()
        .filter(|(_, count)| **count == 1)
        .map(|(label, _)| (*label).to_owned())
        .collect();
    let mut next_num: BTreeMap<&str, usize> = BTreeMap::new();
    raw.iter()
        .map(|base| {
            if counts.get(base.as_str()).copied().unwrap_or(0) <= 1 {
                return base.clone();
            }
            let counter = next_num.entry(base.as_str()).or_insert(0);
            loop {
                *counter += 1;
                let candidate = format!("{base} ({counter})");
                if used.insert(candidate.clone()) {
                    return candidate;
                }
            }
        })
        .collect()
}

/// Assign collision-free suffixes to duplicate labels ordered by `stable_keys` so reordering
/// items (for example activating another saved account) keeps each item's suffix stable.
pub(in crate::settings::providers) fn unique_labels_stable(
    raw: &[String],
    stable_keys: &[String],
) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in raw {
        *counts.entry(item.as_str()).or_insert(0) += 1;
    }
    let mut used: std::collections::HashSet<String> = counts
        .iter()
        .filter(|(_, count)| **count == 1)
        .map(|(label, _)| (*label).to_owned())
        .collect();
    let mut out = raw.to_vec();
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (idx, base) in raw.iter().enumerate() {
        if counts.get(base.as_str()).copied().unwrap_or(0) > 1 {
            groups.entry(base.as_str()).or_default().push(idx);
        }
    }
    for (base, mut indices) in groups {
        indices.sort_by(|&a, &b| {
            stable_keys
                .get(a)
                .map(String::as_str)
                .unwrap_or("")
                .cmp(stable_keys.get(b).map(String::as_str).unwrap_or(""))
                .then_with(|| a.cmp(&b))
        });
        let mut counter = 0usize;
        for idx in indices {
            loop {
                counter += 1;
                let candidate = format!("{base} ({counter})");
                if used.insert(candidate.clone()) {
                    out[idx] = candidate;
                    break;
                }
            }
        }
    }
    out
}
