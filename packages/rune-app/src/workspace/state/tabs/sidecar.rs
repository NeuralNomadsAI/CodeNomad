use super::super::{State, Tab, Tx, Ui, busy, capture, history_budget};
use super::activation::{activate, stash};
use super::close::close_ordinary;
use super::navigation::{append_tab, can_new, select};
use crate::launcher::remote_sidecars::same_remote_server;

pub(crate) fn sidecar_tab_active(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.sidecar_activation.is_some())
}

impl Ui {
    pub(crate) fn allows_active_sidecar(&self) -> bool {
        matches!(self.entries[self.active].saved, Tab::SideCar(_))
    }

    pub(crate) fn active_sidecar_tab_key(&self) -> Option<String> {
        let entry = self.entries.get(self.active)?;
        matches!(entry.saved, Tab::SideCar(_)).then(|| entry.key.clone())
    }
}

pub(crate) fn allows_active_sidecar(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_none_or(|ui| ui.allows_active_sidecar())
}

pub(crate) fn active_sidecar_tab_key(s: &State) -> Option<String> {
    s.workspace.as_ref()?.active_sidecar_tab_key()
}

/// Close confirmed removals when the window is free. Remote tabs carry their own receipt;
/// only host tabs can be pruned against the host's catalogue.
pub(crate) fn close_unlisted_sidecar_tabs(s: &mut State, tx: &mut Tx) -> bool {
    let Some(ui) = s.workspace.as_ref().filter(|_| !busy(s)) else {
        return false;
    };
    let has_host_tab = ui
        .entries
        .iter()
        .any(|entry| matches!(entry.saved, Tab::SideCar(_)) && entry.remote_sidecar.is_none());
    let listed = if has_host_tab {
        crate::settings::listed_sidecar_ids(s)
    } else {
        None
    };
    if has_host_tab && listed.is_none() {
        crate::settings::reread_stale_sidecars(s);
    }
    let keys: Vec<_> = ui
        .entries
        .iter()
        .filter_map(|entry| {
            let Tab::SideCar(id) = &entry.saved else {
                return None;
            };
            let removed = match &entry.remote_sidecar {
                Some((item, _)) => entry.remote_sidecar_removed && item.id == *id,
                None => listed.as_ref().is_some_and(|items| !items.contains(id)),
            };
            removed.then(|| entry.key.clone())
        })
        .collect();
    if keys.is_empty() {
        return false;
    }
    let tabs = |s: &State| {
        s.workspace.as_ref().map_or(0, |ui| {
            ui.entries
                .iter()
                .filter(|entry| matches!(entry.saved, Tab::SideCar(_)))
                .count()
        })
    };
    let before = tabs(s);
    for key in keys {
        close_ordinary(s, &key, tx);
    }
    tabs(s) != before
}

pub(in crate::workspace::state) fn poll_sidecar_activation(s: &mut State, tx: &mut Tx) -> bool {
    let Some((id, remote)) = s.workspace.as_ref().and_then(|ui| {
        let (key, opened) = ui.sidecar_activation.as_ref()?;
        let entry = &ui.entries[ui.active];
        match &entry.saved {
            Tab::SideCar(id) if !opened && key == &entry.key && !entry.remote_sidecar_removed => {
                Some((id.clone(), entry.remote_sidecar.clone()))
            }
            _ => None,
        }
    }) else {
        return false;
    };
    let mark_opened = |s: &mut State| {
        if let Some((_, opened)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
        {
            *opened = true;
        }
    };
    if let Some((sidecar, backend)) = remote {
        mark_opened(s);
        crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
        return true;
    }
    if !crate::settings::can_pick_sidecar(s) {
        return false;
    }
    crate::settings::ensure_sidecars_loaded(s);
    let Some(sidecar) = crate::settings::sidecars_snapshot(s)
        .into_iter()
        .find(|sidecar| sidecar.id == id && sidecar.status.is_running())
    else {
        return false;
    };
    mark_opened(s);
    crate::preview::open_sidecar(s, sidecar, tx);
    true
}

pub(crate) fn open_sidecar_tab(s: &mut State, id: &str, tx: &mut Tx) {
    if !can_new(s) {
        return;
    }
    append_tab(s, Tab::SideCar(id.to_owned()), tx);
    crate::launcher::remember_sidecar_recent(s, id, crate::launcher::recent::now_epoch_ms());
    poll_sidecar_activation(s, tx);
}

/// Opens a saved server's SideCar in a tab bound to that server's connection.
pub(crate) fn open_remote_sidecar_in_tab(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: crate::backend::Backend,
    tx: &mut Tx,
) -> bool {
    let bound = (sidecar.clone(), backend.clone());
    let set = |s: &mut State| {
        if let Some(ui) = &mut s.workspace {
            let active = ui.active;
            ui.entries[active].remote_sidecar = Some(bound.clone());
            ui.entries[active].remote_sidecar_removed = false;
            // A new revision so the snapshot saved next replaces the one taken as a host SideCar.
            ui.changed();
        }
    };
    if !open_sidecar_tab_entry(s, sidecar, Some(backend), Some(&set), tx) {
        return false;
    }
    crate::launcher::remote_sidecars::remember(s, bound.1, &bound.0.id);
    true
}

pub(crate) fn open_sidecar_in_tab(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: Option<crate::backend::Backend>,
    tx: &mut Tx,
) -> bool {
    if let Some(key) = open_tab_for_host_sidecar(s, &sidecar.id) {
        select(s, &key, tx);
        if active_sidecar_tab_key(s).as_ref() != Some(&key) {
            return false;
        }
        crate::launcher::remember_sidecar_recent(
            s,
            &sidecar.id,
            crate::launcher::recent::now_epoch_ms(),
        );
        return true;
    }
    open_sidecar_tab_entry(s, sidecar, backend, None, tx)
}

fn open_sidecar_tab_entry(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: Option<crate::backend::Backend>,
    bind: Option<&dyn Fn(&mut State)>,
    tx: &mut Tx,
) -> bool {
    let sidecar_id = sidecar.id.clone();
    let is_host_sidecar = bind.is_none();
    if s.workspace.is_none() {
        let opened = match backend {
            Some(backend) => {
                crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
                true
            }
            None => crate::preview::open_sidecar(s, sidecar, tx),
        };
        if opened && is_host_sidecar {
            crate::launcher::remember_sidecar_recent(
                s,
                &sidecar_id,
                crate::launcher::recent::now_epoch_ms(),
            );
        }
        return opened;
    }
    let replace_blank = s
        .workspace
        .as_ref()
        .is_some_and(|ui| !busy(s) && matches!(ui.entries[ui.active].saved, Tab::Blank));
    if replace_blank {
        s.notifications.supersede_navigation();
        stash(s);
        let key = if let Some(ui) = &mut s.workspace {
            let item = &mut ui.entries[ui.active];
            item.saved = Tab::SideCar(sidecar.id.clone());
            item.selected_server = None;
            item.project = None;
            item.binding = None;
            item.cache = None;
            let key = item.key.clone();
            ui.changed();
            Some(key)
        } else {
            None
        };
        activate(s, tx);
        if let Some(key) = key {
            tx.scroll_into_view_in(
                rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
                format!("t-{key}"),
            );
        }
        history_budget::enforce(s);
        capture(s);
    } else if can_new(s) {
        append_tab(s, Tab::SideCar(sidecar.id.clone()), tx);
    } else {
        return false;
    }
    if let Some(bind) = bind {
        bind(s);
        capture(s);
    }
    if let Some((_, opened)) = s
        .workspace
        .as_mut()
        .and_then(|ui| ui.sidecar_activation.as_mut())
    {
        *opened = true;
    }
    let opened = match backend {
        Some(backend) => {
            crate::preview::open_sidecar_with_backend(s, sidecar, backend, tx);
            true
        }
        None => crate::preview::open_sidecar(s, sidecar, tx),
    };
    if !opened
        && let Some((_, flag)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
    {
        *flag = false;
    }
    if is_host_sidecar {
        crate::launcher::remember_sidecar_recent(
            s,
            &sidecar_id,
            crate::launcher::recent::now_epoch_ms(),
        );
    }
    true
}

pub(crate) fn open_tab_for_host_sidecar(s: &State, sidecar_id: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::SideCar(id) if entry.remote_sidecar.is_none() && id == sidecar_id => {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

impl Ui {
    pub(crate) fn update_remote_sidecar(
        &mut self,
        backend: &crate::backend::Backend,
        id: &str,
        updated: Option<&codenomad_client::sidecars::SideCar>,
    ) {
        let mut renamed = false;
        for entry in &mut self.entries {
            if let Some((item, owner)) = &mut entry.remote_sidecar
                && item.id == id
                && same_remote_server(owner, backend)
            {
                entry.remote_sidecar_removed = updated.is_none();
                if let Some(updated) = updated {
                    renamed |= item.name != updated.name;
                    *item = updated.clone();
                }
            }
        }
        if renamed {
            self.changed();
        }
    }
}

pub(crate) fn open_tab_for_remote_sidecar(
    s: &State,
    server: &crate::backend::Backend,
    sidecar_id: &str,
) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::SideCar(id)
            if id == sidecar_id
                && entry
                    .remote_sidecar
                    .as_ref()
                    .is_some_and(|(_, backend)| same_remote_server(backend, server)) =>
        {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

pub(crate) fn open_host_sidecar_tabs(s: &State) -> Vec<(String, String)> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    ui.entries
        .iter()
        .filter_map(|entry| match &entry.saved {
            Tab::SideCar(id) if entry.remote_sidecar.is_none() => {
                Some((id.clone(), entry.key.clone()))
            }
            _ => None,
        })
        .collect()
}
