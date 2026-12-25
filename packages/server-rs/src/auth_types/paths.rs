//! Which paths a paired device reaches, shared by the HTTPS gate and the saved-server relay.
use axum::http::Method;

/// A paired computer reaches what a paired browser does: everything but the host's own routes. What
/// belongs to a browser (its login, push subscription and host memory opt-in) has its own rules.
pub(crate) fn paired_server_path(path: &str, method: &Method) -> bool {
    let within = |root: &str| path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'));
    if within("/api/auth") {
        return path == "/api/auth/status" && matches!(*method, Method::GET | Method::HEAD);
    }
    (path.starts_with("/api/") || path.starts_with("/workspaces/"))
        && !within("/api/push")
        && !within("/api/memory")
        && !is_host_only_path(path, method)
}

/// What stays on the host for every paired device.
pub(crate) fn is_host_only_path(path: &str, method: &Method) -> bool {
    // Paired browsers can clear their device cookie.
    if path == "/api/auth/logout" && *method == Method::POST {
        return false;
    }
    // Paired browsers manage their own Web Push subscription and resolve opaque route tokens.
    if (matches!(*method, Method::GET | Method::HEAD) && path == "/api/push/status")
        || (matches!(*method, Method::PUT | Method::DELETE) && path == "/api/push/subscription")
        || (matches!(*method, Method::GET | Method::HEAD)
            && path.strip_prefix("/api/push/routes/").is_some_and(super::valid_push_route_token))
    {
        return false;
    }
    if (path == crate::service::SHUTDOWN_PATH || path == "/api/server/restart") && *method == Method::POST {
        return false;
    }
    // `REMOTE_MANAGEMENT_READS`: the status is the one management read open to devices.
    if matches!(*method, Method::GET | Method::HEAD) && path == "/api/remote-control/status" {
        return false;
    }
    if matches!(
        path,
        "/login"
            | "/api/auth/login"
            | "/api/auth/token"
            | "/api/auth/password"
            | "/api/auth/logout"
            | "/api/server/update"
            | "/api/server/restart"
    ) || (path.starts_with("/api/auth/") && path != "/api/auth/status")
    {
        return true;
    }
    const LOCAL_ONLY_PREFIXES: &[&str] = &[
        "/auth/",
        "/api/backends/",
        "/api/host/",
        "/api/remote-control/",
        "/api/remote-proxy/",
        "/api/remote-servers/",
        "/sidecars/",
        "/previews/",
        "/api/push/",
    ];
    LOCAL_ONLY_PREFIXES.iter().any(|prefix| path.starts_with(prefix) || path == prefix.trim_end_matches('/'))
}

/// The request path, refused when a segment decodes to something the router and the rules below
/// would read differently.
pub(crate) fn route_path(uri: &axum::http::Uri) -> Option<String> {
    let path = uri.path();
    if uri.scheme().is_some()
        || uri.authority().is_some()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains(['\\', ';', '#'])
        || path.as_bytes().iter().enumerate().any(|(i, b)| {
            *b == b'%' && !path.as_bytes().get(i + 1..i + 3).is_some_and(|x| x.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    let mut output = String::new();
    let media_route = path.starts_with("/api/workspaces/") && path[1..].split('/').nth(3) == Some("session-media");
    for (index, segment) in path[1..].split('/').enumerate() {
        let decoded = percent_encoding::percent_decode_str(segment).decode_utf8().ok()?;
        // The instance storage route accepts encoded physical paths as its
        // final key, and rechecks them against an open workspace.
        let storage = index == 3 && path.starts_with("/api/storage/instances/");
        let media_id = media_route && matches!(index, 4 | 5);
        // The capability tail belongs to the upstream path, not to the app router.
        let preview_tail = index >= 2 && path.starts_with("/previews/");
        if decoded == "."
            || decoded == ".."
            || decoded.contains('\0')
            || (!media_id && !preview_tail && decoded.contains([';', '#', '?']))
            || (!storage && !media_id && decoded.contains('/'))
            || (!storage && !media_id && decoded.contains('\\'))
            || (!storage && !media_id && !preview_tail && decoded.contains('%'))
        {
            return None;
        }
        output.push('/');
        // Axum matches static segments literally; never classify an encoded
        // alias as a static security route it won't actually dispatch.
        output.push_str(segment);
    }
    Some(output)
}

#[cfg(test)]
#[test]
fn a_paired_computer_reaches_everything_but_the_hosts_own_routes() {
    for (method, path) in [
        (Method::GET, "/api/meta"),
        (Method::GET, "/api/auth/status"),
        (Method::PUT, "/api/workspaces/ws-1/session-favorites/ses_1"),
        (Method::DELETE, "/api/a-feature-added-tomorrow"),
        (Method::POST, "/workspaces/ws-1/instance/api/session"),
        (Method::POST, "/api/host/shutdown"),
        (Method::POST, "/api/server/restart"),
        (Method::GET, "/api/remote-control/status"),
        (Method::GET, "/api/native-developer/channel"),
    ] {
        assert!(paired_server_path(path, &method), "{method} {path}");
    }
    for (method, path) in [
        (Method::POST, "/api/auth/status"),
        (Method::POST, "/api/auth/logout"),
        (Method::POST, "/api/auth/token"),
        (Method::GET, "/api/memory/settings"),
        (Method::POST, "/api/memory"),
        (Method::GET, "/api/push/status"),
        (Method::PUT, "/api/push/subscription"),
        (Method::GET, "/api/backends/a/api/meta"),
        (Method::GET, "/api/remote-servers/ssh-hosts"),
        (Method::POST, "/api/remote-control/pairings"),
        (Method::POST, "/api/remote-control/start"),
        (Method::POST, "/api/server/update"),
        (Method::GET, "/api/server/restart"),
        (Method::GET, "/sidecars/docs/"),
        (Method::GET, "/previews/token/"),
        (Method::GET, "/login"),
        (Method::GET, "/"),
    ] {
        assert!(!paired_server_path(path, &method), "{method} {path}");
    }
}
