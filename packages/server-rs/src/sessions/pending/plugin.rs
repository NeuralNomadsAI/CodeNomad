//! Native plugin readiness polling for workspace locations.

use std::time::Duration;

use serde_json::Value;

/// `READINESS_WAIT_MS`.
const READINESS_WAIT: Duration = Duration::from_secs(5);
/// Short bound for an empty `GET /api/plugin` catalogue (`[]`) while a cold Location activates.
const EMPTY_CATALOGUE_WAIT: Duration = Duration::from_millis(500);
pub const CODENOMAD_PLUGIN: &str = "codenomad";

pub enum PluginWait {
    TimedOut,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::sessions) enum PluginPollMode {
    /// Late-provisioned plugins (e.g. `codenomad`) may appear after other plugins
    /// are already active in the Location.
    Provisioned,
    /// Built-in or unprovisioned plugins are absent once the Location reports a settled non-empty
    /// catalogue without them.
    Builtin,
}

impl PluginPollMode {
    /// How our own plugin's catalogue reads: provisioned late while provisioning is active.
    pub(in crate::sessions) fn codenomad(endpoint: &std::sync::Arc<crate::opencode::Endpoint>) -> Self {
        if crate::bundled_plugins::lifecycle::provisioning_active(endpoint) { Self::Provisioned } else { Self::Builtin }
    }
}

fn settled_non_active(status: &str) -> bool {
    matches!(status, "failed" | "disabled" | "inactive" | "unloaded")
}

fn settled_status(status: Option<&str>) -> bool {
    matches!(status, Some("active" | "failed" | "disabled" | "inactive" | "unloaded"))
}

/// Whether the folder's settled catalogue holds no `plugin` that could answer. One read, no wait.
pub(in crate::sessions) async fn plugin_absent(
    plugin: &str,
    directory: &str,
    mode: PluginPollMode,
    request: reqwest::RequestBuilder,
) -> bool {
    let Ok(listed) = request.query(&[("location[directory]", directory)]).send().await else { return false };
    if !listed.status().is_success() {
        return false;
    }
    let Ok(catalogue) = crate::opencode::read_json(listed, 1024 * 1024).await else { return false };
    let Some(rows) = catalogue["data"].as_array() else { return false };
    catalogue["location"]["directory"] == directory
        && match rows.iter().find(|row| row["id"] == plugin) {
            Some(entry) => entry["state"]["status"].as_str().is_some_and(settled_non_active),
            // Still to come when it is provisioned.
            None => {
                mode == PluginPollMode::Builtin
                    && !rows.is_empty()
                    && rows.iter().all(|row| settled_status(row["state"]["status"].as_str()))
            }
        }
}

pub(in crate::sessions) async fn await_plugin_with_mode(
    plugin: &str,
    directory: &str,
    deadline: tokio::time::Instant,
    mode: PluginPollMode,
    request: impl Fn() -> Option<reqwest::RequestBuilder>,
) -> Result<(), PluginWait> {
    poll_plugin_until_mode(plugin, directory, deadline.min(tokio::time::Instant::now() + READINESS_WAIT), mode, request)
        .await
}

pub(in crate::sessions) async fn poll_plugin_until_mode(
    plugin: &str,
    directory: &str,
    deadline: tokio::time::Instant,
    mode: PluginPollMode,
    request: impl Fn() -> Option<reqwest::RequestBuilder>,
) -> Result<(), PluginWait> {
    let mut empty_deadline: Option<tokio::time::Instant> = None;
    loop {
        let now = tokio::time::Instant::now();
        let effective_deadline = empty_deadline.map_or(deadline, |limit| deadline.min(limit));
        let left = effective_deadline.saturating_duration_since(now);
        if left.is_zero() {
            return Err(if now >= deadline { PluginWait::TimedOut } else { PluginWait::Failed });
        }
        let listed = request()
            .ok_or(PluginWait::Failed)?
            .query(&[("location[directory]", directory)])
            .timeout(left)
            .send()
            .await;
        let catalogue: Value = match listed {
            Err(e) if e.is_timeout() => {
                return Err(if tokio::time::Instant::now() >= deadline {
                    PluginWait::TimedOut
                } else {
                    PluginWait::Failed
                });
            }
            Err(_) => return Err(PluginWait::Failed),
            Ok(r) if !r.status().is_success() => return Err(PluginWait::Failed),
            Ok(r) => crate::opencode::read_json(r, 1024 * 1024).await.map_err(|_| PluginWait::Failed)?,
        };
        if catalogue["location"]["directory"] != directory {
            return Err(PluginWait::Failed);
        }
        let Some(rows) = catalogue["data"].as_array() else {
            return Err(PluginWait::Failed);
        };
        if let Some(entry) = rows.iter().find(|p| p["id"] == plugin) {
            match entry["state"]["status"].as_str() {
                Some("active") => return Ok(()),
                Some(status) if settled_non_active(status) => return Err(PluginWait::Failed),
                _ => empty_deadline = None,
            }
        } else if mode == PluginPollMode::Builtin {
            if rows.is_empty() {
                empty_deadline.get_or_insert_with(|| tokio::time::Instant::now() + EMPTY_CATALOGUE_WAIT);
            } else if rows.iter().all(|row| settled_status(row["state"]["status"].as_str())) {
                return Err(PluginWait::Failed);
            } else {
                empty_deadline = None;
            }
        }
        let effective_deadline = empty_deadline.map_or(deadline, |limit| deadline.min(limit));
        let remaining = effective_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(if tokio::time::Instant::now() >= deadline {
                PluginWait::TimedOut
            } else {
                PluginWait::Failed
            });
        }
        tokio::time::sleep(Duration::from_millis(50).min(remaining)).await;
    }
}
