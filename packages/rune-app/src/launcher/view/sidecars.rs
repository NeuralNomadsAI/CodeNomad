//! Inline SideCars catalog rendered inside the Home Browse card.
use crate::{
    State,
    launcher::{self, recent},
    screen, settings,
    strings::t,
    workspace,
};
use codenomad_client::sidecars::{SideCar, SideCarStatus};
use rune::{El, Tx, col};
use rune_theme_codenomad::{Space, launcher as theme, layout::Layout};

pub(super) const CATALOG_ROW_KEY: &str = "launcher-browse-sidecars";
pub(super) const BACK_BUTTON_KEY: &str = "sidecars-back";
pub(super) const NEW_SIDECAR_BUTTON_KEY: &str = "launcher-new-sidecar";

pub(super) fn enter(s: &mut State, tx: &mut Tx) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if !launcher::sidecars_supported(l) {
        return;
    }
    l.browse_sidecars = true;
    tx.focus(BACK_BUTTON_KEY, true);
}

pub(super) fn back(s: &mut State, tx: &mut Tx) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.saved_server.is_some() || !l.browse_sidecars {
        return false;
    }
    l.browse_sidecars = false;
    tx.focus(CATALOG_ROW_KEY, true);
    true
}

pub(super) fn open_or_focus(s: &mut State, sidecar: SideCar, tx: &mut Tx) {
    if !sidecar.status.is_running() {
        return;
    }
    if let Some(tab_key) = workspace::open_tab_for_host_sidecar(s, &sidecar.id) {
        launcher::remember_sidecar_recent(s, &sidecar.id, recent::now_epoch_ms());
        workspace::select(s, &tab_key, tx);
    } else {
        workspace::open_sidecar_in_tab(s, sidecar, None, tx);
    }
}

pub(super) fn view(s: &State, sidecars: &[SideCar], disabled: bool) -> El {
    let scope = s.input_scope.clone();
    let mut body = col().full_width().child(theme::sidecars_navigation_header(
        BACK_BUTTON_KEY,
        t("remoteBrowse.back"),
        disabled,
        screen::action_tx(&scope, |s, tx| {
            back(s, tx);
        }),
        t("settings.nav.sidecars"),
        NEW_SIDECAR_BUTTON_KEY,
        t("folderSelection.newSidecar"),
        disabled,
        screen::action_tx(&scope, |s, _| {
            settings::open_sidecars(s);
        }),
    ));
    if sidecars.is_empty() {
        return body.child(
            rune_theme_codenomad::feedback::EmptyState::row(t("sidecars.settings.empty"))
                .pad(Space::Lg)
                .centered()
                .build(),
        );
    }
    for sidecar in sidecars {
        let status_key = match sidecar.status {
            SideCarStatus::Running => "sidecars.status.running",
            SideCarStatus::Stopped => "sidecars.status.stopped",
        };
        let row_key = format!("launcher-sidecar-{}", sidecar.id);
        let row_disabled = disabled || !sidecar.status.is_running();
        let open_badge = workspace::open_tab_for_host_sidecar(s, &sidecar.id).map(|tab_key| {
            let badge_a11y = format!(
                "{} · {}",
                t("folderSelection.recent.switchToOpenProject"),
                sidecar.name
            );
            theme::open_badge_button(
                &format!("launcher-sidecar-open-{}", sidecar.id),
                t("folderSelection.recent.openBadge"),
                &badge_a11y,
                t("folderSelection.recent.switchToOpenProject"),
                disabled,
                screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
                    workspace::select(s, &tab_key, tx);
                }),
            )
        });
        let open_target = sidecar.clone();
        body = body.child(theme::sidecar_browse_row(
            &row_key,
            &sidecar.name,
            t(status_key),
            open_badge,
            row_disabled,
            screen::action_tx(&scope, move |s, tx| {
                open_or_focus(s, open_target.clone(), tx);
            }),
        ));
    }
    body
}
