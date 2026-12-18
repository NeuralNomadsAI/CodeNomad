use super::{Preferences, providers};
use crate::State;

pub(super) fn poll_provider_catalogue(s: &State, shared: &mut Preferences, bound: bool) {
    let watch = s.screen.launcher().and_then(|l| l.catalogue_watch.as_ref());
    let observation = watch.map(|watch| watch.take_provider_changes());
    let location_changes = watch
        .map(|watch| watch.take_provider_location_changes())
        .unwrap_or_default();
    let moves = watch
        .map(|watch| watch.take_provider_moves())
        .unwrap_or_default();
    let stats_changes = watch.map(|watch| {
        watch.take_stats_changes(
            shared
                .provider_target
                .as_ref()
                .map(|target| target.location().0),
        )
    });
    let integration_changes = watch.map(|watch| watch.take_integration_changes());
    let mission_catalog_changes = watch.map(|watch| watch.take_mission_catalog_changes());
    let (changes, stopped, generation) = observation.map_or_else(
        || (Default::default(), Default::default(), None),
        |(changes, stopped, generation)| (changes, stopped, Some(generation)),
    );
    if shared.provider_target.is_some() {
        // The catalogue follows the project connection, including saved-server relays.
        let backend = match s.screen.launcher() {
            Some(launcher) => launcher.connection.clone(),
            None => shared.backend.clone(),
        };
        let old = shared
            .provider_target
            .as_ref()
            .map(|target| target.revision());
        let old_authority = shared
            .provider_target
            .as_ref()
            .map(|target| (target.location().0.to_owned(), target.authority()));
        let mut native_changed = false;
        if let Some(target) = &mut shared.provider_target {
            if !target.validate(s, backend.as_ref(), &changes, &moves, &stopped, generation) {
                shared.provider_target = None;
                shared.missions.revoke_location();
            } else {
                if let Some((_, status)) = stats_changes.as_ref() {
                    native_changed = target.observe_native_status(*status);
                }
                if target.matches(&location_changes) {
                    target.invalidate_location();
                }
            }
        }
        if old_authority.as_ref().is_some_and(|(w, a)| {
            shared
                .provider_target
                .as_ref()
                .is_some_and(|t| t.location().0 != w || t.authority() != *a)
        }) {
            shared.missions.revoke_location();
        }
        let stats_changed = shared
            .provider_target
            .as_mut()
            .zip(stats_changes.as_ref())
            .is_some_and(|(target, (changes, status))| target.stats_catalogue(changes, *status));
        let integrations_changed = shared
            .provider_target
            .as_mut()
            .zip(integration_changes.as_ref())
            .is_some_and(|(target, (changes, session_changes))| {
                target.integrations_catalogue(changes, session_changes)
            });
        let mission_catalog_changed = shared
            .provider_target
            .as_mut()
            .zip(mission_catalog_changes.as_ref())
            .is_some_and(|(target, changes)| target.mission_catalog_catalogue(changes));
        let location_state_changed = shared
            .provider_target
            .as_mut()
            .is_some_and(providers::Target::sync_location_state);
        if (old
            != shared
                .provider_target
                .as_ref()
                .map(|target| target.revision())
            || !matches!(changes, codenomad_client::stream::CatalogueChanges::None)
            || native_changed
            || bound
            || stats_changed
            || integrations_changed
            || mission_catalog_changed
            || location_state_changed)
            && let Some(wake) = &shared.window_wake
        {
            wake();
        }
    }
}
