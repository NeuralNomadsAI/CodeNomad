use serde_json::json;

use super::{
    Cached, State, load,
    owned::Owned,
    save,
    shared::{FAILED, Failed, Quota, hash, jwt, num, reason, text},
    subscriptions,
};
use crate::shared::now_ms;

struct Codex {
    identity: String,
    key: String,
    account: String,
}

enum CodexReadError {
    Native,
    Unusable(Failed),
}

async fn codex_selected(
    owned: &Owned<'_>,
    requested: &str,
    recognized: &mut bool,
) -> Result<Option<Codex>, CodexReadError> {
    use CodexReadError::{Native, Unusable};
    let p = owned.provider(requested).await.map_err(|_| Native)?;
    if p["integrationID"].as_str().unwrap_or(requested) != "openai" {
        return Ok(None);
    }
    *recognized = true;
    let i = owned.binding("integration", "openai").await.map_err(|_| Native)?;
    let c = i["connections"].as_array().ok_or(Native)?.first().ok_or(Unusable(FAILED))?;
    if c["type"] != "credential" || c["method"] != "oauth" || c["status"]["status"] == "needs_auth" {
        return Err(Unusable(FAILED));
    }
    let entries = owned.native("/api/credential", false).await.map_err(|_| Native)?;
    let e = entries["data"]
        .as_array()
        .ok_or(Native)?
        .iter()
        .find(|e| e["active"] == true && e["id"] == c["id"] && e["integrationID"] == "openai")
        .ok_or(Unusable(FAILED))?;
    let v = &e["value"];
    if v["type"] != "oauth" {
        return Err(Unusable(FAILED));
    }
    if v["methodID"] == "chatgpt-token-sharing" {
        return Err(Unusable(reason("openai-token-sharing-unsupported")));
    }
    if !matches!(v["methodID"].as_str(), Some("chatgpt-browser" | "chatgpt-headless"))
        || v["expires"].as_f64().is_none_or(|n| n <= (now_ms() + 120_000) as f64)
        || text(&v["access"]).is_none()
    {
        return Err(Unusable(FAILED));
    }
    let access = v["access"].as_str().ok_or(Unusable(FAILED))?;
    let claims = jwt(access);
    if num(&claims["exp"]).is_some_and(|n| n * 1000.0 <= (now_ms() + 120_000) as f64) {
        return Err(Unusable(FAILED));
    }
    let account = text(&v["metadata"]["accountID"])
        .or_else(|| text(&claims["https://api.openai.com/auth"]["chatgpt_account_id"]))
        .ok_or(Unusable(FAILED))?;
    let identity = hash(&json!([e["integrationID"], e["id"], v["methodID"], account, v["expires"], access]));
    Ok(Some(Codex { identity, key: access.into(), account: account.into() }))
}

pub(super) async fn read(state: &State, scope: &Owned<'_>, requested: &str) -> Option<(Quota, u64)> {
    let mut recognized = ["openai", "codex", "chatgpt"].iter().any(|name| requested.eq_ignore_ascii_case(name));
    let slot = hash(&json!([
        scope.endpoint.url.as_str(),
        scope.endpoint.pid,
        scope.endpoint.password,
        scope.directory,
        requested
    ]));
    let flight = state.flight(&format!("codex:{slot}"));
    let invalidate = |generation: Option<u64>| {
        let mut active = flight.codex.lock().unwrap();
        if generation.is_none_or(|generation| active.generation == generation) {
            active.generation += 1;
            active.identity = None;
            state.codex.lock().unwrap().retain(|cached| cached.slot != slot);
        }
    };
    let before_selection = flight.codex.lock().unwrap().generation;
    let selected = match codex_selected(scope, requested, &mut recognized).await {
        Ok(Some(selected)) => selected,
        Err(CodexReadError::Native) => return recognized.then(|| (Err(FAILED), now_ms())),
        outcome => {
            // A missing binding races a positive selection just like two different credentials.
            invalidate(None);
            return match outcome {
                Err(CodexReadError::Unusable(e)) => Some((Err(e), now_ms())),
                _ => None,
            };
        }
    };
    // Observe account changes before joining the provider lane, fencing any older read in flight.
    let generation = {
        let mut active = flight.codex.lock().unwrap();
        if active.identity.as_deref() != Some(selected.identity.as_str()) {
            if active.generation != before_selection {
                // Overlapping native reads disagree; neither observation can confirm the cached quota.
                active.generation += 1;
                active.identity = None;
                state.codex.lock().unwrap().retain(|cached| cached.slot != slot);
                return Some((Err(FAILED), now_ms()));
            }
            active.generation += 1;
            active.identity = Some(selected.identity.clone());
            state.codex.lock().unwrap().retain(|cached| cached.slot != slot || cached.identity == selected.identity);
        }
        active.generation
    };
    let still_selected = async || match codex_selected(scope, requested, &mut false).await {
        Ok(Some(now)) if now.identity == selected.identity => true,
        Err(CodexReadError::Native) => false,
        _ => {
            invalidate(Some(generation));
            false
        }
    };
    let confirm_cached = async |stamp| {
        if still_selected().await {
            let active = flight.codex.lock().unwrap();
            if active.generation == generation
                && let Some(cached) = load(&state.codex, &slot, &selected.identity)
                && cached.1 == stamp
            {
                return cached;
            }
        }
        (Err(FAILED), now_ms())
    };
    if let Some((_, stamp)) = load(&state.codex, &slot, &selected.identity) {
        return Some(confirm_cached(stamp).await);
    }

    // Only the provider read needs a shared lane. Warm callers validate native authority concurrently.
    let (lock, waited) = match flight.lock.try_lock() {
        Ok(lock) => (lock, false),
        Err(_) => (flight.lock.lock().await, true),
    };
    if let Some((_, stamp)) = load(&state.codex, &slot, &selected.identity) {
        drop(lock);
        return Some(confirm_cached(stamp).await);
    }
    if waited && !still_selected().await {
        return Some((Err(FAILED), now_ms()));
    }
    if flight.codex.lock().unwrap().generation != generation {
        return Some((Err(FAILED), now_ms()));
    }
    let result = subscriptions::codex(state.http(), &selected.key, &selected.account).await;
    let stamp = now_ms();
    if !still_selected().await {
        return Some((Err(FAILED), now_ms()));
    }
    let active = flight.codex.lock().unwrap();
    if active.generation != generation {
        return Some((Err(FAILED), now_ms()));
    }
    save(
        &mut state.codex.lock().unwrap(),
        Cached {
            slot,
            identity: selected.identity,
            expires: stamp + if result.is_ok() { 60_000 } else { 5_000 },
            stamp,
            reading: result.clone(),
        },
        128,
    );
    Some((result, stamp))
}
