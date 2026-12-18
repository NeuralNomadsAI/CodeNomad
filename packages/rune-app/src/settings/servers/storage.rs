use super::super::preferences::Owner;
use codenomad_client::settings::servers::{self, RemoteServerProfile, ServerError};

fn add_server_profile(
    profiles: &mut Vec<RemoteServerProfile>,
    mut profile: RemoteServerProfile,
) -> Result<(), ServerError> {
    stamp_profile_timestamps(&mut profile.extra, &current_iso_timestamp());
    servers::append_profile(profiles, profile)
}

fn apply_server_edit(
    current: &mut RemoteServerProfile,
    original: &RemoteServerProfile,
    draft: RemoteServerProfile,
    change_target: bool,
) -> Result<(), ServerError> {
    if change_target {
        // Address, SSH and TLS policy are confirmed together.
        if !servers::same_destination(original, current) {
            return Err(ServerError::Conflict);
        }
        current.base_url = draft.base_url;
        current.skip_tls_verify = draft.skip_tls_verify;
        current.tls_pin = draft.tls_pin;
        current.ssh = draft.ssh;
    }
    if draft.name != original.name {
        current.name = draft.name;
    }
    Ok(())
}

pub(super) async fn remove_saved_profile(
    backend: &crate::backend::Backend,
    profile: &RemoteServerProfile,
) -> Result<(serde_json::Value, Option<ServerError>), ServerError> {
    let snapshot = servers::mutate_profiles(backend, |profiles| {
        if profiles
            .iter()
            .find(|saved| saved.id == profile.id)
            .is_some_and(|saved| !servers::same_destination(saved, profile))
        {
            return Err(ServerError::Conflict);
        }
        profiles.retain(|saved| saved.id != profile.id);
        Ok(())
    })
    .await?;
    let cleanup_error = servers::forget(backend, &profile.id).await.err();
    Ok((snapshot, cleanup_error))
}

pub(super) async fn save_server_profile(
    backend: &crate::backend::Backend,
    original: Option<&RemoteServerProfile>,
    draft: RemoteServerProfile,
    link: Option<&str>,
    change_target: bool,
) -> Result<serde_json::Value, ServerError> {
    if let Some(link) = link {
        servers::save_paired_profile(backend, original, &draft, link).await?;
        return Owner::State
            .read(backend)
            .await
            .map_err(|_| ServerError::Save);
    }
    servers::mutate_profiles(backend, |profiles| {
        if let Some(original) = original {
            let current = profiles
                .iter_mut()
                .find(|profile| profile.id == original.id)
                .ok_or(ServerError::Conflict)?;
            apply_server_edit(current, original, draft, change_target)?;
            stamp_profile_timestamps(&mut current.extra, &current_iso_timestamp());
            Ok(())
        } else {
            add_server_profile(profiles, draft)
        }
    })
    .await
}

fn current_epoch_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
    }
}

pub(super) fn epoch_ms_to_iso8601(ms: u64) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    // Howard Hinnant's civil-from-days algorithm (UTC proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn current_iso_timestamp() -> String {
    epoch_ms_to_iso8601(current_epoch_ms())
}

fn stamp_profile_timestamps(extra: &mut serde_json::Map<String, serde_json::Value>, now_iso: &str) {
    if !extra.get("createdAt").is_some_and(|v| v.is_string()) {
        extra.insert("createdAt".to_owned(), serde_json::json!(now_iso));
    }
    extra.insert("updatedAt".to_owned(), serde_json::json!(now_iso));
}
