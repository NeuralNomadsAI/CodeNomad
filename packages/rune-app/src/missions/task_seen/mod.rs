//! Mission task-seen persistence re-exports and Solid client-state migration loader.
pub(crate) use crate::mission_seen::*;

#[cfg(all(not(test), not(target_arch = "wasm32")))]
fn extend_client_state(seen: &mut SolidSeen, scope: &str, bytes: &[u8]) {
    crate::panel_layout::visit_layouts(bytes, |layout| {
        for (key, value) in layout {
            if let Some(value) = value.as_str() {
                seen.add(scope, key, value);
            }
        }
        false
    });
}

#[cfg(not(test))]
pub(super) async fn load_solid_seen(
    scope: &str,
    page: &codenomad_client::missions::DirectoryPage,
) -> SolidSeen {
    let scope = solid_suffix(&serde_json::json!([scope, page.project_id]).to_string());
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::task::spawn_blocking(move || {
            let mut seen = SolidSeen::default();
            if let Ok(profile) = crate::platform::data_profiles::active() {
                profile
                    .visit_solid_state_files(|bytes| extend_client_state(&mut seen, &scope, bytes));
            }
            seen
        })
        .await
        .unwrap_or_default()
    }
    #[cfg(target_arch = "wasm32")]
    {
        use codenomad_client::missions::DirectoryRows;
        let mut seen = SolidSeen::default();
        if let DirectoryRows::Summaries(rows) = &page.rows
            && let Some(storage) =
                web_sys::window().and_then(|window| window.local_storage().ok()?)
        {
            let baseline = format!("mission-tasks-seen-since-{scope}");
            let keys = rows
                .iter()
                .map(|row| format!("mission-tasks-seen-{scope}-{}", solid_suffix(&row.id)));
            for key in std::iter::once(baseline).chain(keys) {
                if let Ok(Some(value)) = storage.get_item(&key) {
                    seen.add(&scope, &key, &value);
                }
            }
        }
        seen
    }
}
