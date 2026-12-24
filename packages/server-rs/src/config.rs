//! Production settings, all read from the environment here (bench switches live in `bench`).
use std::{env, ffi::OsString};

/// `CNRS_BUILD_VERSION=<release version> cargo build`, else the crate version:
/// published as `serverVersion` and by `--version`.
pub const VERSION: &str = match option_env!("CNRS_BUILD_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// Pinned base64 minisign public key (`TAURI_UPDATER_PUBKEY`) used by `codenomad-rs --upgrade`.
pub const UPDATER_PUBKEY: Option<&str> = option_env!("TAURI_UPDATER_PUBKEY");

/// An install environment naming a daemon record instead of the daemon's profile: refused, since
/// discovery through the CLI without that profile would reach the account's own daemon.
pub fn service_record_named() -> bool {
    env::var_os("CNRS_OPENCODE_SERVICE_FILE").is_some()
}

pub fn remote_control() -> String {
    env::var("CODENOMAD_REMOTE_CONTROL").unwrap_or_default()
}

pub(crate) fn is_alpha_version(label: &str) -> bool {
    let Some((_, rest)) = label.split_once('-') else {
        return false;
    };
    let pre = rest.split_once('+').map_or(rest, |(p, _)| p);
    let first = pre.split(['.', '-']).next().unwrap_or("");
    first.eq_ignore_ascii_case("alpha")
}

pub(crate) fn update_feed(server: &serde_json::Map<String, serde_json::Value>) -> &'static str {
    resolve_update_feed(server.get("updateFeed").and_then(serde_json::Value::as_str), VERSION)
}

pub(crate) fn resolve_update_feed(saved: Option<&str>, current_version: &str) -> &'static str {
    match saved {
        Some("alpha") => "alpha",
        Some("preview") => "preview",
        Some("stable") => "stable",
        _ => {
            if is_alpha_version(current_version) {
                "alpha"
            } else {
                let label = current_version.to_ascii_lowercase();
                if label.contains("-dev-") || label.contains("-dev.") { "preview" } else { "stable" }
            }
        }
    }
}

const INVALID_ALLOWED_ORIGINS: &str = "CODENOMAD_ALLOWED_ORIGINS must contain comma-separated HTTP(S) origins";

pub fn allowed_origins() -> Result<Vec<String>, &'static str> {
    match env::var("CODENOMAD_ALLOWED_ORIGINS") {
        Ok(value) => parse_allowed_origins(&value),
        Err(env::VarError::NotPresent) => Ok(Vec::new()),
        Err(env::VarError::NotUnicode(_)) => Err(INVALID_ALLOWED_ORIGINS),
    }
}

fn parse_allowed_origins(value: &str) -> Result<Vec<String>, &'static str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| {
            if !origin.contains('*')
                && reqwest::Url::parse(origin).is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https") && url.origin().ascii_serialization() == origin
                })
            {
                Ok(origin.to_owned())
            } else {
                Err(INVALID_ALLOWED_ORIGINS)
            }
        })
        .collect()
}

/// Optional self-hosted OpenTunnel API URL; defaults to the hosted relay when unset.
pub fn remote_control_api() -> Option<String> {
    env::var("CODENOMAD_REMOTE_CONTROL_API").ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Launched as `serve`: never follows the positional launch's `CNRS_*` switches.
static SERVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DESKTOP_DAEMON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_serve() {
    SERVE.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub fn set_desktop_daemon() {
    DESKTOP_DAEMON.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub fn desktop_daemon() -> bool {
    #[cfg(test)]
    if let Some(desktop) = TEST_DESKTOP_DAEMON.with(std::cell::Cell::get) {
        return desktop;
    }
    DESKTOP_DAEMON.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn serve() -> bool {
    #[cfg(test)]
    if let Some(serve) = TEST_SERVE.with(std::cell::Cell::get) {
        return serve;
    }
    SERVE.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static TEST_SERVE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static TEST_DESKTOP_DAEMON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_serve_for_test<R>(build: impl FnOnce() -> R) -> R {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_SERVE.with(|mode| mode.set(self.0));
        }
    }
    let _restore = Restore(TEST_SERVE.with(|mode| mode.replace(Some(true))));
    build()
}

#[cfg(test)]
pub(crate) fn with_desktop_daemon_for_test<R>(build: impl FnOnce() -> R) -> R {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_DESKTOP_DAEMON.with(|mode| mode.set(self.0));
        }
    }
    let _restore = Restore(TEST_DESKTOP_DAEMON.with(|mode| mode.replace(Some(true))));
    build()
}

/// Whether this server writes files of its own in the configuration of the connected OpenCode: an installed one. A
/// fixture or a development launch only when asked, so that trying one never writes into a real OpenCode.
pub fn writes_opencode_files() -> bool {
    installed()
}
/// A server without `missions.sqlite` creates it, taking over the Missions an older CodeNomad left in its OpenCode
/// plugin, and removes what that CodeNomad installed in OpenCode. A fixture or a debug build asks for it with
/// `CODENOMAD_MISSIONS_ENGINE=server`, so that trying one never touches the installed application.
pub fn server_missions() -> bool {
    (installed() && !cfg!(debug_assertions)) || env::var("CODENOMAD_MISSIONS_ENGINE").as_deref() == Ok("server")
}
/// Whether this server answers for Missions: an installed one, or one asked to run them.
pub fn answers_missions() -> bool {
    installed() || server_missions()
}
/// `serve`, or a service of `install/`, which starts the server positionally: with the environment those scripts
/// write, or the one those of 2.0.7 wrote.
fn installed() -> bool {
    serve() || env::var_os("CNRS_WRITE_OPENCODE_FILES").is_some() || service_of_2_0_7()
}
/// A service installed by CodeNomad 2.0.7, whose environment and update scripts an update keeps.
pub fn service_of_2_0_7() -> bool {
    !serve() && env::var_os("CNRS_PROVISION_PLUGINS").is_some()
}
pub fn native_parent() -> bool {
    env::var("CODENOMAD_NATIVE_PARENT").as_deref() == Ok("1")
}
/// `CODENOMAD_NATIVE_BROWSER_AUTOMATION=0`: the host has no browser automation.
pub fn native_browser_automation_unavailable() -> bool {
    env::var("CODENOMAD_NATIVE_BROWSER_AUTOMATION").as_deref() == Ok("0")
}
/// `automationBridgeDirectory`: `%LOCALAPPDATA%` on Windows, else `$XDG_RUNTIME_DIR/codenomad`,
/// else `~/.config/codenomad`, each with `automation-bridges`.
pub fn automation_bridges() -> Option<std::path::PathBuf> {
    let var = |name: &str| env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let base = match var("LOCALAPPDATA").filter(|_| cfg!(windows)) {
        Some(local) => local.join("CodeNomad"),
        None => match var("XDG_RUNTIME_DIR") {
            Some(runtime) => runtime.join("codenomad"),
            None => var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?.join(".config").join("codenomad"),
        },
    };
    Some(base.join("automation-bridges"))
}
/// Confines the OpenCode configuration folder of a test bench.
pub fn opencode_profile_root() -> Option<OsString> {
    // A service of 2.0.7 names its own with the variable of that version.
    let older = || env::var_os("CNRS_PLUGIN_PROFILE_ROOT").filter(|_| service_of_2_0_7());
    env::var_os("CNRS_OPENCODE_PROFILE_ROOT").or_else(older).filter(|_| !serve())
}

#[cfg(test)]
mod tests {
    use super::parse_allowed_origins;

    #[test]
    fn allowed_origins_require_canonical_http_origins() {
        assert_eq!(
            parse_allowed_origins(
                " https://internal.vpn.example.com, ,http://ui.example.test:8080,https://[fd00::1]:8443, "
            )
            .unwrap(),
            ["https://internal.vpn.example.com", "http://ui.example.test:8080", "https://[fd00::1]:8443"]
        );
        assert!(parse_allowed_origins(" , ").unwrap().is_empty());
        for value in [
            "*",
            "null",
            "https://",
            "https://code.test/",
            "https://code.test/path",
            "https://code.test?",
            "https://code.test#fragment",
            "https://code.test:443",
            "http://code.test:80",
            "https://CODE.test",
            "https://code.test:65536",
            "https://user:pass@code.test",
            "https://*.code.test",
            "file:///test",
            "https://code.test,invalid",
        ] {
            assert!(parse_allowed_origins(value).is_err(), "{value}");
        }
    }
}
