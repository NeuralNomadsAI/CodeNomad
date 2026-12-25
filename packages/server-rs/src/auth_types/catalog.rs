//! Reviewed server-device route catalog enforced for remote server-device requests.
use axum::http::Method;
use regex::Regex;
use std::sync::LazyLock;

// Intersection of the reviewed TS server-device catalog (`SERVER_DEVICE_ROUTES`)
// and Rust's implemented endpoints, with the browser hold and desktop automation routes a
// relayed Rune window serves. Enforced for server-device requests; paired
// browsers are filtered by `is_host_only_path` to match `gate.ts`.
pub(crate) static CATALOG: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
    ("GET",r"^/api/(?:meta|events|auth/status|filesystem(?:/files/content)?|storage/(?:state/ui|config/(?:ui|server))|panel-extensions|workspaces)$"),
    ("POST",r"^/api/filesystem/folders$"),
    ("POST",r"^/api/panel-extensions(?:/inspect)?$"),
    ("PATCH DELETE",r"^/api/panel-extensions/[^/]+$"),
    ("GET",r"^/api/panel-scripts(?:/(?:catalog|integrations))?$"),
    ("POST",r"^/api/panel-scripts(?:/(?:inspect|catalog/install|integrations/install))?$"),
    ("PATCH DELETE",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}$"),
    ("GET",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/sources$"),
    ("POST",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/(?:call|worktree|viewport-frame)$"),
    ("PUT",r"^/api/panel-scripts/[a-z][a-z0-9-]{1,39}\.[a-z][a-z0-9-]{1,39}/data$"),
    ("GET",r"^/api/workspaces/[^/]+(?:/(?:background-shells|git-branches|repository-source|worktrees|pending-requests|permission/saved|sessions/[^/]+/(?:permission-receipts|automations|goal|context/usage|export|jobs)))?$"),
    ("POST",r"^/api/workspaces/[^/]+/sessions/[^/]+/automations/[^/]+/(?:pause|resume|run)$"),
    ("POST",r"^/api/workspaces/[^/]+/sessions/[^/]+/jobs/cancel$"),
    ("PATCH DELETE",r"^/api/workspaces/[^/]+/sessions/[^/]+/automations/[^/]+$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/sessions/[^/]+/permission-mode$"),
    ("GET",r"^/api/workspaces/[^/]+/(?:files(?:/preview|/search|/content|/content-search)?|worktrees/[^/]+/(?:git-status|git-diff|git-history(?:/[a-f0-9]+)?))$"),
    ("PUT",r"^/api/workspaces/[^/]+/files/content$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:git-init|worktrees/[^/]+/git-(?:(?:stage|unstage)(?:/literal)?|discard(?:/confirmed)?|commit|commit-amend/(?:[a-f0-9]{40}|[a-f0-9]{64})))$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:worktrees|sessions/(?:import|[^/]+/worktree))$"),
    ("DELETE",r"^/api/workspaces/[^/]+/worktrees/[^/]+$"),
    // `instance/api` delegates route and ownership enforcement to `opencode_proxy::relay`.
    ("GET POST PUT PATCH DELETE",r"^/workspaces/[^/]+/instance/api/.+$"),
    ("GET",r"^/api/(?:missions(?:/v3)?/playbooks|workspaces/[^/]+/missions(?:/v3(?:/summaries|/msn_[a-z0-9_-]+(?:/map|/text)?)?|/msn_[a-z0-9_-]+/content))$"),
    ("PATCH DELETE",r"^/api/workspaces/[^/]+/missions(?:/v3)?/msn_[a-z0-9_-]+$"),
    ("GET",r"^/api/workspaces/[^/]+/missions/creation/[A-Za-z0-9_-]+$"),
    ("GET",r"^/api/workspaces/[^/]+/missions/calendars$"),
    ("POST",r"^/api/workspaces/[^/]+/missions/calendars/[A-Za-z0-9_-]{3,100}/(?:pause|resume)$"),
    ("POST",r"^/api/workspaces/[^/]+/missions(?:/v3(?:/msn_[a-z0-9_-]+/control)?|/panel-page|/msn_[a-z0-9_-]+/(?:control|recover))?$"),
    ("GET PUT DELETE",r"^/api/storage/instances/[^/]+$"),
    ("PATCH",r"^/api/storage/(?:state/ui|config/[^/]+)$"),
    ("GET",r"^/api/(?:remote-control/status|config-files)$"),
    ("GET POST",r"^/api/opencode/(?:update|login-start)$"),
    ("POST",r"^/api/(?:opencode/service|host/shutdown|server/restart)$"),
    ("GET",r"^/api/opencode/logs$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/provider-accounts/[^/]+$"),
    ("DELETE",r"^/api/quota-waits/[^/]+$"),
    ("GET PUT",r"^/api/config-files/[^/]+/content$"),
    ("POST",r"^/api/storage/binaries/validate$"),
    ("POST",r"^/api/(?:client-connections/pong|workspaces(?:/clone|/creation/cancel|/[^/]+/creation/release)?)$"),
    ("GET POST",r"^/api/workspaces/temporary$"),
    ("POST",r"^/api/workspaces/temporary/abandon$"),
    ("POST",r"^/api/workspaces/[^/]+/(?:keep|discard)$"),
    ("POST",r"^/api/workspaces/[^/]+/session-history/(?:outline|outlinePreview|window|query|ranked|prune|fork)$"),
    ("POST",r"^/api/workspaces/[^/]+/session-pruning/(?:preview|prune)$"),
    ("GET",r"^/api/workspaces/[^/]+/session-attachment/[^/]+/[^/]+/[0-9]+/[a-f0-9]{64}$"),
    ("GET",r"^/api/workspaces/[^/]+/session-media/[^/]+/[^/]+/[^/]+/[^/]+/[^/]+$"),
    ("DELETE",r"^/api/workspaces/[^/]+$"),
    ("GET",r"^/api/panel-extensions/[^/]+/panel$"),
    ("GET PUT",r"^/api/workspaces/[^/]+/(?:websearch-settings|image-settings|subagent-depth)$"),
    ("GET PATCH",r"^/api/workspaces/[^/]+/plugin-controls$"),
    ("POST DELETE",r"^/api/workspaces/[^/]+/plugin-sources$"),
    ("GET",r"^/api/workspaces/[^/]+/integrations$"),
    ("GET",r"^/api/workspaces/[^/]+/integrations/[^/]+/(?:hosts|binding)$"),
    ("POST",r"^/api/workspaces/[^/]+/integrations/[^/]+/(?:install|attach|detach|install-host)$"),
    ("GET POST",r"^/api/sidecars$"),
    ("GET",r"^/api/speech/capabilities$"),
    // The live voice WebSocket of a saved server's session, relayed by its paired host.
    ("GET",r"^/api/speech/conversation/live$"),
    ("POST",r"^/api/speech/(?:transcribe|synthesize/stream)$"),
    ("POST",r"^/api/previews$"),
    ("DELETE",r"^/api/previews/[^/]+$"),
    ("GET",r"^/api/usage/[^/]+$"),
    ("PUT DELETE",r"^/api/sidecars/[^/]+$"),
    ("PUT DELETE",r"^/api/native-browser/holds/[0-9a-fA-F-]{36}$"),
    ("GET POST",r"^/api/native-browser/holds/[0-9a-fA-F-]{36}/channel$"),
    ("GET DELETE",r"^/api/native-developer/channel$"),
    ("POST",r"^/api/native-developer/channel/[0-9a-fA-F-]{36}/reply$"),
    ("GET",r"^/api/workspaces/[^/]+/service-usage(?:/(?:owner|cache))?$"),
    ("GET",r"^/api/direct/threads(?:/dth_[A-Za-z0-9_-]{1,60})?$"),
    ("POST",r"^/api/direct/threads/dth_[A-Za-z0-9_-]{1,60}/(?:replies|read|forms/[A-Za-z0-9_-]{1,120}/reply)$"),
    ("DELETE",r"^/api/direct/threads/dth_[A-Za-z0-9_-]{1,60}/forms/[A-Za-z0-9_-]{1,120}$"),
    ("GET",r"^/api/(?:telegram|discord|slack)/status$"),
    ("PUT DELETE",r"^/api/(?:telegram|discord|slack)/(?:config|bindings/dth_[A-Za-z0-9_-]{1,60})$"),
    ("POST DELETE",r"^/api/(?:telegram|discord|slack)/pairing$"),
    ("DELETE",r"^/api/(?:telegram/chats|(?:discord|slack)/channels)/[^/]+$"),
    ("POST",r"^/api/(?:telegram|discord|slack)/test$"),
].into_iter().map(|(method,path)|(method,Regex::new(path).unwrap())).collect()
});

pub(crate) fn in_catalog(method: &Method, path: &str) -> bool {
    let effective = if *method == Method::HEAD { "GET" } else { method.as_str() };
    CATALOG.iter().any(|(methods, pat)| methods.split(' ').any(|m| m == effective) && pat.is_match(path))
}
