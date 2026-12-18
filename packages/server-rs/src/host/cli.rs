//! `codenomad serve` with the reference's grammar and defaults (`parseCliOptions`, `resolveConfigLocation`):
//! a flag wins over its `CLI_*`/`CODENOMAD_*` variable, which wins over the default; bare words such
//! as `serve` are ignored. Options with no ported effect are accepted, or refused when ignoring them
//! would silently drop what was asked (`--launch`, `--upgrade`).
use std::{
    collections::HashMap,
    env,
    ffi::{OsStr, OsString},
    net::IpAddr,
    path::PathBuf,
    time::Duration,
};

use super::{Bind, Launch, TlsSettings, listen_config::yield_http_port, log_file, ui};
use crate::{
    auth_types,
    remote_control::cli_pair::Operation,
    settings::document::{Location, destination},
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Value,
    Flag,
    Optional,
}
use Kind::*;

const OPTIONS: [(&str, Kind, &str); 28] = [
    ("host", Value, "CLI_HOST"),
    ("host-from-config", Flag, ""),
    ("https", Value, "CLI_HTTPS"),
    ("http", Value, "CLI_HTTP"),
    ("https-port", Value, "CLI_HTTPS_PORT"),
    ("http-port", Value, "CLI_HTTP_PORT"),
    ("tls-key", Value, "CLI_TLS_KEY"),
    ("tls-cert", Value, "CLI_TLS_CERT"),
    ("tls-ca", Value, "CLI_TLS_CA"),
    ("tlsSANs", Value, "CLI_TLS_SANS"),
    ("workspace-root", Value, "CLI_WORKSPACE_ROOT"),
    ("unrestricted-root", Flag, "CLI_UNRESTRICTED_ROOT"),
    ("config", Value, "CLI_CONFIG"),
    ("log-level", Value, "CLI_LOG_LEVEL"),
    ("log-destination", Value, "CLI_LOG_DESTINATION"),
    ("ui-dir", Value, "CLI_UI_DIR"),
    ("ui-dev-server", Value, "CLI_UI_DEV_SERVER"),
    ("ui-no-update", Flag, "CLI_UI_NO_UPDATE"),
    ("ui-auto-update", Value, "CLI_UI_AUTO_UPDATE"),
    ("ui-manifest-url", Value, "CLI_UI_MANIFEST_URL"),
    ("launch", Flag, "CLI_LAUNCH"),
    ("username", Value, "CODENOMAD_SERVER_USERNAME"),
    ("password", Value, "CODENOMAD_SERVER_PASSWORD"),
    ("auth-cookie-name", Value, "CODENOMAD_AUTH_COOKIE_NAME"),
    ("generate-token", Flag, "CODENOMAD_GENERATE_TOKEN"),
    ("remote-control", Flag, "CLI_REMOTE_CONTROL"),
    ("dangerously-skip-auth", Flag, "CODENOMAD_SKIP_AUTH"),
    ("upgrade", Optional, ""),
];

pub enum Command {
    Serve(Box<Launch>),
    ServeFromConfig(Box<Launch>),
    Pair(Location, Operation),
    /// `--upgrade [stable|preview|alpha]`: self-update standalone `codenomad-rs`.
    Upgrade(super::upgrade::Options),
    /// `--version` or `--help`: printed, exit 0.
    Print(String),
}

/// Whether these arguments use the CLI rather than the positional bench launch.
pub fn serves(args: &[String]) -> bool {
    args.first().is_none_or(|first| matches!(first.as_str(), "serve" | "pair") || first.starts_with('-'))
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    parse_with_env(
        args,
        super::native_parent::available(),
        env::var_os("CODENOMAD_LOCKED_HOST").as_deref(),
        env::var_os("CLI_LOG_DESTINATION").as_deref(),
        env::var("CLI_LOG_LEVEL").ok().as_deref(),
    )
}

#[cfg(test)]
fn parse_with_policy(args: &[String], native_parent: bool, locked: Option<&OsStr>) -> Result<Command, String> {
    parse_with_env(
        args,
        native_parent,
        locked,
        env::var_os("CLI_LOG_DESTINATION").as_deref(),
        env::var("CLI_LOG_LEVEL").ok().as_deref(),
    )
}

fn parse_with_env(
    args: &[String],
    native_parent: bool,
    locked: Option<&OsStr>,
    log_destination_env: Option<&OsStr>,
    log_level_env: Option<&str>,
) -> Result<Command, String> {
    let pair = args.first().is_some_and(|arg| arg == "pair");
    let mut given: HashMap<&str, Option<String>> = HashMap::new();
    let mut rest = args.iter().skip(usize::from(pair)).peekable();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--" => break,
            "-v" | "--version" => return Ok(Command::Print(crate::config::VERSION.into())),
            "-h" | "--help" => return Ok(Command::Print(help())),
            word if !pair && (!word.starts_with('-') || word == "-") => continue,
            _ => {}
        }
        let unknown = || format!("unknown option '{arg}'");
        let body = arg.strip_prefix("--").ok_or_else(unknown)?;
        let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v.to_owned())));
        let pair_options = [
            ("config", Value, "CLI_CONFIG"),
            ("invite", Flag, ""),
            ("name", Value, ""),
            ("days", Value, ""),
            ("invites", Flag, ""),
            ("revoke-invite", Value, ""),
            ("with-devices", Flag, ""),
        ];
        let options: &[_] = if pair { &pair_options } else { &OPTIONS };
        let &(name, kind, _) = options.iter().find(|o| o.0 == name).ok_or_else(unknown)?;
        let value = match (kind, inline) {
            (Flag, Some(_)) => return Err(format!("option '--{name}' does not take an argument")),
            (Flag, None) => None,
            (_, Some(value)) => Some(value),
            (Value, None) => Some(
                rest.next_if(|next| next.as_str() != "--" && (!pair || !next.starts_with("--")))
                    .cloned()
                    .ok_or_else(|| format!("option '--{name} <value>' argument missing"))?,
            ),
            (Optional, None) => rest.next_if(|next| !(next.len() > 1 && next.starts_with('-'))).cloned(),
        };
        given.insert(name, value);
    }
    let variable = |name: &str| OPTIONS.iter().find(|o| o.0 == name).map(|o| o.2).filter(|v| !v.is_empty());
    let value = |name: &str| given.get(name).cloned().flatten().or_else(|| env::var(variable(name)?).ok());
    let path =
        |name: &str| given.get(name).cloned().flatten().map(OsString::from).or_else(|| env::var_os(variable(name)?));
    let explicit =
        |name: &str| given.contains_key(name) || variable(name).and_then(env::var_os).is_some_and(|v| !v.is_empty());
    let flag = |name: &str| Ok::<_, String>(variable(name).map_or(Ok(false), switch)? || given.contains_key(name));
    let settings = || Location::resolve(&value("config").unwrap_or_default());
    if pair {
        if crate::bench::fixture_requested() {
            return Err("The pair command is unavailable in a bench launch".into());
        }
        return Ok(Command::Pair(settings(), pair_operation(&given)?));
    }
    if let Some(raw_feed) = given.get("upgrade") {
        let feed = match raw_feed.as_deref() {
            Some(value) => Some(super::upgrade::Feed::parse(value).ok_or_else(|| {
                format!("unsupported update channel '{value}' for --upgrade (expected stable, preview, or alpha)")
            })?),
            None => None,
        };
        return Ok(Command::Upgrade(super::upgrade::Options { feed, check_only: false }));
    }
    if flag("launch")? {
        return Err("--launch is not supported by the Rust server".into());
    }
    flag("ui-no-update")?;

    let remote_control = if crate::bench::fixture_requested() {
        if given.contains_key("remote-control") {
            return Err("--remote-control is unavailable in a bench launch".into());
        }
        false
    } else {
        flag("remote-control")?
    };
    let policy = env::var("CODENOMAD_REMOTE_CONTROL").unwrap_or_default();
    if !policy.is_empty() && !policy.trim().eq_ignore_ascii_case("disabled") {
        return Err("CODENOMAD_REMOTE_CONTROL accepts only \"disabled\"".into());
    }
    if remote_control && !policy.is_empty() {
        return Err(crate::remote_control::REMOTE_CONTROL_DISABLED.into());
    }
    let locked = locked.unwrap_or_default().to_str().ok_or("CODENOMAD_LOCKED_HOST must be an address")?;
    let locked_host = parse_locked_host(locked)?;
    let host_locked = locked_host.is_some();
    let enabled = |name: &str, default: &str| {
        matches!(
            value(name).unwrap_or(default.into()).trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "y" | "on"
        )
    };
    let (https, http) = (enabled("https", "true"), enabled("http", "false"));
    if !https && !http {
        return Err("At least one listener must be enabled (--https or --http)".into());
    }
    let port = |name: &str, default: u16| value(name).map_or(Ok(default), |v| parse_port(&v));
    let (https_port, http_port) = (port("https-port", 9898)?, port("http-port", 9899)?);
    let root =
        path("workspace-root").map_or_else(env::current_dir, |p| Ok(PathBuf::from(p))).map_err(|e| e.to_string())?;
    let unrestricted = flag("unrestricted-root")?;
    let settings = settings();
    let (base, yaml) = (settings.base.clone(), settings.config.clone());
    let raw_log_destination = given
        .get("log-destination")
        .cloned()
        .flatten()
        .map(OsString::from)
        .or_else(|| log_destination_env.map(OsStr::to_os_string));
    let log_destination = log_file::resolve_destination(raw_log_destination.as_deref(), &base);
    let raw_log_level = given.get("log-level").cloned().flatten().or_else(|| log_level_env.map(str::to_owned));
    let log_level = log_file::Level::parse(raw_log_level.as_deref());

    let host_override = value("host");
    let from_config =
        native_parent && https && given.contains_key("host-from-config") && !host_locked && host_override.is_none();
    let host = if let Some(locked) = locked_host {
        locked
    } else if let Some(host) = host_override {
        resolve_host(&host, "--host")?
    } else {
        "127.0.0.1".into()
    };
    let ip: IpAddr =
        host.parse().map_err(|_| format!("--host {host}: the Rust server listens on IP addresses only"))?;
    let loopback = IpAddr::from([127, 0, 0, 1]);
    // `httpBindHost`: loopback unless HTTP is the only, non-desktop listener.
    let http_ip = if http && !https && !native_parent { ip } else { loopback };
    if http_ip != loopback {
        return Err(format!("--host {host}: the Rust server serves HTTP on 127.0.0.1 only"));
    }
    let tls = [path("tls-key"), path("tls-cert"), path("tls-ca")];
    if tls[0].is_some() != tls[1].is_some() {
        return Err("--tls-key and --tls-cert must be provided together".into());
    }
    let https = https.then(|| TlsSettings {
        bind: Bind { ip, port: https_port, fallback: !explicit("https-port") },
        name: if ip == loopback || ip.is_unspecified() {
            "localhost".into()
        } else if ip.is_ipv6() {
            format!("[{ip}]")
        } else {
            ip.to_string()
        },
        dir: base.join("tls"),
        files: if tls[0].is_some() { tls } else { Default::default() },
        sans: value("tlsSANs").unwrap_or_default(),
    });
    let skip = flag("dangerously-skip-auth")?;
    let auth = auth_types::Settings {
        username: value("username").unwrap_or(auth_types::DEFAULT_USERNAME.into()),
        password: value("password"),
        file: Some(yaml.parent().unwrap_or(&base).join("auth.json")),
        cookie: auth_types::cookie_name(value("auth-cookie-name").as_deref()),
        token: flag("generate-token")?,
        managed_local: native_parent,
        skip,
        idle: timeout("CODENOMAD_SESSION_IDLE_SECONDS", 86400)?,
        absolute: timeout("CODENOMAD_SESSION_ABSOLUTE_SECONDS", 7 * 86400)?,
    };
    let ui = match value("ui-dev-server") {
        Some(url) => ui::Source::Dev(reqwest::Url::parse(&url).map_err(|e| format!("--ui-dev-server: {e}"))?),
        None if explicit("ui-dir") => ui::Source::Dir(path("ui-dir").unwrap_or_default().into(), "override"),
        None => ui::Source::bundled(),
    };
    let mut http =
        Bind { ip: http_ip, port: if http { http_port } else { 0 }, fallback: !(http && explicit("http-port")) };
    yield_http_port(&mut http, https.as_ref());
    let launch = Box::new(Launch {
        root,
        identity: destination(&yaml).ok().map(|path| PathBuf::from(format!("{}.server-id", path.display()))),
        data: base,
        settings,
        log_destination,
        log_level,
        unrestricted,
        // No saved selection is read yet: the default OpenCode installation.
        binary: PathBuf::new(),
        host_locked,
        http,
        https,
        auth,
        ui,
        serve: true,
        remote_control,
    });
    Ok(if from_config { Command::ServeFromConfig(launch) } else { Command::Serve(launch) })
}

/// `codenomad-rs <root> <identity.json> <port or 0> <opencode binary or "">` (bench and user
/// service): password `CNRS_SERVER_PASSWORD`, HTTPS from `CNRS_HTTPS_BIND`, `CNRS_HTTPS_NAME`,
/// `CNRS_TLS_KEY`/`CERT`/`CA` and `CNRS_TLS_SANS`, data beside the identity file.
pub fn positional(args: &[String]) -> Result<Launch, Box<dyn std::error::Error>> {
    let [root, identity, port, binary, tail @ ..] = args else {
        return Err("usage: codenomad-rs <root> <identity.json> <port or 0> <opencode binary or \"\">".into());
    };
    let identity = PathBuf::from(identity);
    let data = identity.with_extension("data");
    let root = if crate::bench::fixture_requested() {
        let private = match tail {
            [] => root,
            [private] => private,
            _ => return Err("Fixture takes at most one explicit private root".into()),
        };
        crate::bench::init_fixture_root(root, private, &identity)?
    } else if !tail.is_empty() {
        return Err("usage: codenomad-rs <root> <identity.json> <port or 0> <opencode binary or \"\">".into());
    } else {
        root.into()
    };
    let https = match env::var("CNRS_HTTPS_BIND").ok() {
        Some(bind) => {
            let bind: std::net::SocketAddr = bind.parse()?;
            Some(TlsSettings {
                bind: Bind { ip: bind.ip(), port: bind.port(), fallback: false },
                name: env::var("CNRS_HTTPS_NAME")?,
                dir: data.join("tls"),
                files: ["CNRS_TLS_KEY", "CNRS_TLS_CERT", "CNRS_TLS_CA"].map(env::var_os),
                sans: env::var("CNRS_TLS_SANS").unwrap_or_default(),
            })
        }
        None => None,
    };
    let auth = auth_types::Settings {
        username: auth_types::DEFAULT_USERNAME.into(),
        password: Some(env::var("CNRS_SERVER_PASSWORD")?),
        file: None,
        cookie: auth_types::DEFAULT_COOKIE.into(),
        token: false,
        managed_local: false,
        skip: false,
        idle: Duration::from_secs(86400),
        absolute: Duration::from_secs(7 * 86400),
    };
    // `CLI_CONFIG` and `CLI_UNRESTRICTED_ROOT` as `serve` reads them; settings beside the data otherwise.
    let settings = Location::resolve(&env::var("CLI_CONFIG").unwrap_or_else(|_| data.to_string_lossy().into_owned()));
    let log_destination = log_file::resolve_destination(env::var_os("CLI_LOG_DESTINATION").as_deref(), &settings.base);
    let log_level = log_file::Level::parse(env::var("CLI_LOG_LEVEL").ok().as_deref());
    Ok(Launch {
        root,
        identity: Some(identity),
        settings,
        log_destination,
        log_level,
        unrestricted: !crate::bench::isolated_opencode() && switch("CLI_UNRESTRICTED_ROOT")?,
        data,
        binary: binary.into(),
        host_locked: false,
        http: Bind { ip: [127, 0, 0, 1].into(), port: port.parse()?, fallback: false },
        https,
        auth,
        ui: match env::var_os("CNRS_FIXTURE_UI_DIR") {
            Some(dir) if crate::bench::native_endpoint_set() => ui::Source::Dir(dir.into(), "bundled"),
            _ => ui::Source::Absent,
        },
        serve: false,
        remote_control: false,
    })
}

fn pair_operation(given: &HashMap<&str, Option<String>>) -> Result<Operation, String> {
    let has = |name| given.contains_key(name);
    let value = |name| given.get(name).and_then(Option::as_deref);
    let label = |raw: &str| {
        let name = raw.trim();
        auth_types::valid_invitation_name(name)
            .then(|| name.to_owned())
            .ok_or("Use an invitation name of 1–80 characters without control characters")
    };
    match (has("invite"), has("invites"), value("revoke-invite")) {
        (true, false, None) if !has("with-devices") => {
            let name = label(value("name").ok_or("--invite requires --name <label>")?)?;
            let days = value("days").map_or(Ok(auth_types::INVITATION_DEFAULT_DAYS), |raw| {
                raw.parse::<u8>()
                    .ok()
                    .filter(|&days| auth_types::valid_invitation_days(days))
                    .ok_or("--days must be an integer between 1 and 30")
            })?;
            Ok(Operation::Invite { name, days })
        }
        (false, list, revoke) if !has("name") && !has("days") => match revoke {
            Some(raw) if !list => Ok(Operation::RevokeInvite { name: label(raw)?, with_devices: has("with-devices") }),
            None if !has("with-devices") => Ok(if list { Operation::Invites } else { Operation::Pair }),
            _ => Err("Use --revoke-invite <name> with optional --with-devices".into()),
        },
        _ => {
            Err("Use --invite --name <label> [--days N], --invites, or --revoke-invite <name> [--with-devices]".into())
        }
    }
}

/// `network-policy.ts`: empty disables the policy, blank fails, otherwise resolves the locked host.
fn parse_locked_host(locked: &str) -> Result<Option<String>, String> {
    if locked.is_empty() {
        return Ok(None);
    }
    if locked.trim().is_empty() {
        return Err("CODENOMAD_LOCKED_HOST must be an address".into());
    }
    resolve_host(locked, "CODENOMAD_LOCKED_HOST").map(Some)
}

/// `parseBooleanSwitchEnv`: switches without a value read their variable strictly.
pub fn switch(name: &str) -> Result<bool, String> {
    match env::var(name).unwrap_or_default().trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" | "" => Ok(false),
        _ => Err(format!("{name} must be 1, true, yes, on, 0, false, no, off, or empty (case-insensitive)")),
    }
}

/// `Number(input)` as an integer port; an empty value is 0, as in the reference.
fn parse_port(input: &str) -> Result<u16, String> {
    let number = if input.trim().is_empty() { Some(0.0) } else { input.trim().parse::<f64>().ok() };
    number
        .filter(|n| n.fract() == 0.0 && (0.0..=65535.0).contains(n))
        .map(|n| n as u16)
        .ok_or_else(|| format!("Port must be an integer between 0 and 65535 (got '{input}')"))
}

/// `resolveHost`: brackets, case and IPv4-mapped IPv6 normalized, `localhost` and empty as 127.0.0.1.
fn resolve_host(input: &str, source: &str) -> Result<String, String> {
    let value = input.trim();
    let value = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(value).to_lowercase();
    if value.is_empty() || value == "localhost" {
        return Ok("127.0.0.1".into());
    }
    if value.contains('%') && value.split('%').next().is_some_and(|v| v.parse::<std::net::Ipv6Addr>().is_ok()) {
        return Err(format!("IPv6 zone identifiers are not supported in {source}"));
    }
    Ok(match value.parse::<IpAddr>() {
        Ok(IpAddr::V6(v6)) => v6.to_ipv4_mapped().map_or(v6.to_string(), |v4| v4.to_string()),
        Ok(ip) => ip.to_string(),
        Err(_) => value,
    })
}

fn timeout(name: &str, default: u64) -> Result<Duration, String> {
    let Ok(value) = env::var(name) else { return Ok(Duration::from_secs(default)) };
    value
        .parse::<u64>()
        .ok()
        .filter(|s| value.bytes().all(|b| b.is_ascii_digit()) && *s > 0 && *s < (1 << 53) / 1000)
        .map(Duration::from_secs)
        .ok_or(format!("{name} must be a positive integer number of seconds"))
}

fn help() -> String {
    let mut text = String::from(
        "Usage: codenomad-rs [serve] [options]\n       codenomad-rs pair [--config <path>]\n       codenomad-rs pair --invite --name <label> [--days N] [--config <path>]\n       codenomad-rs pair --invites [--config <path>]\n       codenomad-rs pair --revoke-invite <name> [--with-devices] [--config <path>]\n\nOptions:\n  -v, --version\n  -h, --help\n",
    );
    for (name, kind, variable) in OPTIONS {
        let value = match kind {
            Value => " <value>",
            Flag => "",
            Optional => " [version]",
        };
        let variable = if variable.is_empty() { String::new() } else { format!("  (env: {variable})") };
        text += &format!("  --{name}{value}{variable}\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::listen_config::open_settings;
    use std::path::Path;

    fn prepared(command: Command) -> Launch {
        let mut launch = match command {
            Command::Serve(launch) => return *launch,
            Command::ServeFromConfig(launch) => *launch,
            _ => panic!("expected serve"),
        };
        launch.settings = open_settings(launch.settings, &mut launch.https, &mut launch.http, true).unwrap().location;
        launch
    }

    fn boot_launch(root: &Path, native: bool, extra: &[&str]) -> Launch {
        let args = ["serve", "--config", root.to_str().unwrap(), "--https=true", "--http=true"]
            .into_iter()
            .chain(extra.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        prepared(parse_with_env(&args, native, None, None, None).unwrap())
    }

    #[test]
    fn regression_boot_b4_first_native_launch_honors_migrated_listening_mode() {
        let root = crate::shared::test_dir("boot-migrate");
        let mut hosts = Vec::new();
        for (file, content) in [
            ("config.json", r#"{"preferences":{"listeningMode":"all"}}"#),
            ("config.yaml", "preferences:\n  listeningMode: all\n"),
        ] {
            let config = root.join(file.replace('.', "-"));
            std::fs::create_dir(&config).unwrap();
            std::fs::write(config.join(file), content).unwrap();
            let launch = || boot_launch(&config, true, &["--host-from-config"]);
            let first = launch();
            let second = launch();
            let restarted = second.https.unwrap().bind.ip;
            assert!(restarted.is_unspecified());
            hosts.push((file, first.https.unwrap().bind.ip, restarted));
        }
        std::fs::remove_dir_all(root).unwrap();
        assert!(hosts.iter().all(|(_, first, second)| first == second), "(file, first, restart): {hosts:?}");
    }

    #[test]
    fn regression_boot_b5_preferred_http_yields_to_explicit_https() {
        let root = crate::shared::test_dir("boot-ports");
        let ordinary = boot_launch(&root, false, &["--host=127.0.0.1"]);
        let chosen = boot_launch(&root, false, &["--host=127.0.0.1", "--https-port=9899"]);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!((ordinary.http.port, ordinary.http.fallback), (9899, true));
        let https = chosen.https.unwrap().bind;
        assert_eq!((https.port, https.fallback), (9899, false));
        assert_ne!(
            (chosen.http.ip, chosen.http.port),
            (https.ip, https.port),
            "HTTP must yield the explicitly requested HTTPS address"
        );
    }

    #[test]
    fn regression_boot_b7_option_terminator_preserves_preferred_ports() {
        let root = crate::shared::test_dir("boot-terminator");
        let ports = |extra: &[&str]| {
            let launch = boot_launch(&root, false, extra);
            let https = launch.https.unwrap().bind;
            (launch.http.port, launch.http.fallback, https.port, https.fallback)
        };
        let defaults = ports(&[]);
        let ignored = ports(&["--", "--http-port=1234", "--https-port=5678"]);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(ignored, defaults, "(HTTP port, fallback, HTTPS port, fallback)");
    }

    #[test]
    fn regression_boot_b7_option_terminator_preserves_bundled_ui() {
        let root = crate::shared::test_dir("boot-ui");
        let source = |extra: &[&str]| match boot_launch(&root, false, extra).ui {
            ui::Source::Dir(dir, kind) => (dir, kind),
            _ => panic!("expected a UI directory"),
        };
        let defaults = source(&[]);
        let ignored = source(&["--", "--ui-dir=other"]);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(ignored, defaults);
    }

    #[test]
    fn pair_requires_inline_syntax_for_values_starting_with_a_double_dash() {
        let parse_pair = |args: &[&str]| parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
        for (args, option) in [
            (&["pair", "--invite", "--name", "--days=1"][..], "name"),
            (&["pair", "--invite", "--name", "Ada", "--days", "--config=test"], "days"),
            (&["pair", "--config", "--invites"], "config"),
            (&["pair", "--revoke-invite", "--with-devices"], "revoke-invite"),
        ] {
            assert_eq!(parse_pair(args).err().unwrap(), format!("option '--{option} <value>' argument missing"));
        }
        assert!(matches!(
            parse_pair(&["pair", "--invite", "--name=--x", "--days=1"]),
            Ok(Command::Pair(_, Operation::Invite { name, days: 1 })) if name == "--x"
        ));
    }

    fn launch(args: &[&str]) -> Result<Launch, String> {
        match parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())? {
            cmd @ (Command::Serve(_) | Command::ServeFromConfig(_)) => Ok(prepared(cmd)),
            Command::Pair(..) => Err("pair".into()),
            Command::Upgrade(_) => Err("upgrade".into()),
            Command::Print(_) => Err("printed".into()),
        }
    }

    /// Tauri's exact arguments (`cli_manager.rs` `build_args`). Variables the grammar reads are left
    /// to the environment of the test process, which sets none of them.
    #[test]
    fn desktop_arguments_and_reference_defaults() {
        let cookie = "codenomad_session_42_1700000000000";
        let prod =
            ["serve", "--host", "127.0.0.1", "--auth-cookie-name", cookie, "--generate-token", "--unrestricted-root"];
        let l = launch(&[&prod[..], &["--https", "true", "--http", "true"]].concat()).unwrap();
        assert!(l.serve && l.auth.token && !l.auth.skip && l.auth.cookie == cookie && l.auth.username == "codenomad");
        assert_eq!((l.http.ip.to_string(), l.http.port, l.http.fallback), ("127.0.0.1".into(), 9899, true));
        let https = l.https.unwrap();
        assert_eq!((https.bind.port, https.bind.fallback, https.name.as_str()), (9898, true, "localhost"));
        assert!(l.data.ends_with(std::path::Path::new(".config").join("codenomad")) && https.dir == l.data.join("tls"));
        assert_eq!(l.identity, Some(l.data.join("config.yaml.server-id")));
        assert_eq!(l.auth.file.unwrap(), l.data.join("auth.json"));
        assert_eq!((l.auth.idle.as_secs(), l.auth.absolute.as_secs()), (86400, 604800));

        let dev = [&prod[..], &["--https", "false", "--http", "true", "--http-port", "0"]].concat();
        let l =
            launch(&[&dev[..], &["--ui-dev-server", "http://localhost:3000", "--log-level", "info"]].concat()).unwrap();
        assert!(l.https.is_none() && (l.http.port, l.http.fallback) == (0, false));
        assert!(matches!(l.ui, ui::Source::Dev(ref u) if u.as_str() == "http://localhost:3000/"));
        let l = launch(&["--http=yes", "--https=0", "--http-port=4100", "--config", "x/custom.yml"]).unwrap();
        assert!(l.https.is_none() && (l.http.port, l.http.fallback) == (4100, false));
        assert!(l.identity.as_deref().is_some_and(|p| p.ends_with("x/custom.yml.server-id")) && l.data.ends_with("x"));
        assert!(
            launch(&["--config", "y/config.json"])
                .unwrap()
                .identity
                .as_deref()
                .is_some_and(|p| p.ends_with("y/config.yaml.server-id"))
        );
        assert!(
            launch(&["--config", "z"])
                .unwrap()
                .identity
                .as_deref()
                .is_some_and(|p| p.ends_with("z/config.yaml.server-id"))
        );
        assert_eq!(launch(&["--auth-cookie-name", " a b;c "]).unwrap().auth.cookie, "a_b_c");
        assert_eq!(launch(&["--host", "LOCALHOST"]).unwrap().https.unwrap().name, "localhost");
        assert_eq!(launch(&["--host", "[::ffff:10.1.2.3]"]).unwrap().https.unwrap().name, "10.1.2.3");
        assert_eq!(launch(&["--host", "::1"]).unwrap().https.unwrap().name, "[::1]");
        // Tauri's "all interfaces" listening mode (`cli_manager.rs` `resolve_listening_host`).
        let all_interfaces = launch(&[
            "serve",
            "--host",
            "0.0.0.0",
            "--auth-cookie-name",
            cookie,
            "--generate-token",
            "--unrestricted-root",
            "--https",
            "true",
            "--http",
            "true",
        ])
        .unwrap();
        assert_eq!(all_interfaces.http.ip.to_string(), "127.0.0.1");
        let https_all = all_interfaces.https.unwrap();
        assert_eq!((https_all.bind.ip.to_string(), https_all.name.as_str()), ("0.0.0.0".into(), "localhost"));
        let ipv6_all = launch(&["--host", "::", "--https", "true", "--http", "true"]).unwrap();
        assert_eq!(ipv6_all.http.ip.to_string(), "127.0.0.1");
        assert_eq!(ipv6_all.https.unwrap().bind.ip.to_string(), "::");
    }

    #[test]
    fn native_launch_uses_selected_config_only_for_unlocked_https_without_host_override() {
        let root = crate::shared::test_dir("listen-config");
        let config = root.join("profile.yml");
        std::fs::write(root.join("config.yaml"), "server:\n  listeningMode: all\n").unwrap();
        let launch = |native, locked: Option<&str>, extra: &[&str]| {
            let args = ["serve", "--host-from-config", "--http", "true", "--config", config.to_str().unwrap()]
                .into_iter()
                .chain(extra.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let launch = prepared(parse_with_policy(&args, native, locked.map(OsStr::new)).unwrap());
            assert_eq!(launch.http.ip.to_string(), "127.0.0.1");
            launch
        };
        let https_host = |launch: Launch| launch.https.unwrap().bind.ip.to_string();
        assert_eq!(https_host(launch(true, None, &[])), "127.0.0.1");
        std::fs::create_dir(&config).unwrap();
        assert_eq!(https_host(launch(true, None, &[])), "127.0.0.1");
        std::fs::remove_dir(&config).unwrap();
        for (contents, expected) in [
            ("server:\n  listeningMode: all # LAN\n", "0.0.0.0"),
            ("server:\n  listeningMode: local\n", "127.0.0.1"),
            ("server:\n  listeningMode: [all]\n", "127.0.0.1"),
            ("server:\n  listeningMode: all\nbroken: [\n", "127.0.0.1"),
            ("server:\n  listeningMode: all\n? [invalid, key]\n: value\n", "127.0.0.1"),
        ] {
            std::fs::write(&config, contents).unwrap();
            assert_eq!(https_host(launch(true, None, &[])), expected, "{contents}");
        }

        std::fs::write(&config, "server:\n  listeningMode: all\n").unwrap();
        let locked = launch(true, Some("127.0.0.1"), &["--host", "::"]);
        assert!(locked.host_locked);
        assert_eq!(https_host(locked), "127.0.0.1");
        assert_eq!(https_host(launch(true, None, &["--host", "127.0.0.1"])), "127.0.0.1");
        assert_eq!(https_host(launch(false, None, &[])), "127.0.0.1");
        assert!(launch(true, None, &["--https", "false"]).https.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn desktop_launch_prefers_the_saved_https_port_without_losing_fallback() {
        let root = crate::shared::test_dir("https-port-config");
        let config = root.join("config.yaml");
        let ports = |contents: &str, native, extra: &[&str]| {
            std::fs::write(&config, contents).unwrap();
            let args = ["serve", "--host-from-config", "--http", "true", "--config", config.to_str().unwrap()]
                .into_iter()
                .chain(extra.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let launch = prepared(parse_with_policy(&args, native, None).unwrap());
            let https = launch.https.unwrap().bind;
            (https.port, https.fallback, launch.http.port)
        };
        assert_eq!(ports("server:\n  httpsPort: 10443\n", true, &[]), (10443, true, 9899));
        // Both interfaces: HTTPS on 0.0.0.0 would share the loopback HTTP port without an error.
        let all = "server:\n  listeningMode: all\n  httpsPort: 9899\n";
        assert_eq!(ports(all, true, &[]), (9899, true, 0));
        assert_eq!(ports("server:\n  httpsPort: 9899\n", true, &[]), (9899, true, 0));
        for invalid in ["80", "70000", "\"10443\"", "null"] {
            assert_eq!(ports(&format!("server:\n  httpsPort: {invalid}\n"), true, &[]), (9898, true, 9899));
        }
        assert_eq!(ports("server:\n  httpsPort: 10443\n", true, &["--https-port", "0"]), (0, false, 9899));
        assert_eq!(ports("server:\n  httpsPort: 10443\n", false, &[]), (9898, true, 9899));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refusals_follow_the_reference_wording() {
        for (args, message) in [
            (&["--https", "no", "--http", "off"][..], "At least one listener must be enabled (--https or --http)"),
            (&["--http-port", "70000"], "Port must be an integer between 0 and 65535 (got '70000')"),
            (&["--http-port", "1.5"], "Port must be an integer between 0 and 65535 (got '1.5')"),
            (&["--host"], "option '--host <value>' argument missing"),
            (&["--bogus"], "unknown option '--bogus'"),
            (&["-x"], "unknown option '-x'"),
            (&["--generate-token=1"], "option '--generate-token' does not take an argument"),
            (&["--tls-key", "k.pem"], "--tls-key and --tls-cert must be provided together"),
            (&["--host", "fe80::1%eth0"], "IPv6 zone identifiers are not supported in --host"),
            (
                &["--upgrade", "1.2.3"],
                "unsupported update channel '1.2.3' for --upgrade (expected stable, preview, or alpha)",
            ),
            (&["--launch"], "--launch is not supported by the Rust server"),
            (
                &["--host", "0.0.0.0", "--https", "false", "--http", "true"],
                "--host 0.0.0.0: the Rust server serves HTTP on 127.0.0.1 only",
            ),
            (
                &["--host", "192.168.1.4", "--https", "false", "--http", "true"],
                "--host 192.168.1.4: the Rust server serves HTTP on 127.0.0.1 only",
            ),
        ] {
            assert_eq!(launch(args).err().as_deref(), Some(message), "{args:?}");
        }
        assert!(matches!(parse(&["serve".into(), "-v".into()]), Ok(Command::Print(v)) if v == crate::config::VERSION));
        assert!(matches!(parse(&["--help".into()]), Ok(Command::Print(h)) if h.contains("--dangerously-skip-auth")));
        assert!(serves(&[]) && serves(&["serve".into()]) && serves(&["--host".into()]) && !serves(&["root".into()]));
        assert_eq!(parse_port(""), Ok(0));
        assert_eq!(resolve_host("  ", "--host"), Ok("127.0.0.1".into()));
        assert_eq!(parse_locked_host(""), Ok(None));
        assert_eq!(parse_locked_host(" \t ").err().as_deref(), Some("CODENOMAD_LOCKED_HOST must be an address"));
        assert_eq!(parse_locked_host(" LOCALHOST "), Ok(Some("127.0.0.1".into())));
        assert_eq!(parse_locked_host("10.20.0.7"), Ok(Some("10.20.0.7".into())));
        assert!(parse_locked_host("fe80::1%eth0").unwrap_err().contains("CODENOMAD_LOCKED_HOST"));
    }

    #[test]
    fn log_destination_and_level_follow_flag_env_and_default_precedence() {
        let parse_log = |args: &[&str], env_dest: Option<&str>, env_level: Option<&str>| {
            let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let Command::Serve(launch) =
                parse_with_env(&owned, false, None, env_dest.map(OsStr::new), env_level).unwrap()
            else {
                panic!("expected serve launch");
            };
            (launch.data, launch.log_destination, launch.log_level)
        };

        let (base, dest, level) = parse_log(&["--config", "cfg/custom.yml"], None, None);
        assert_eq!(dest, log_file::Destination::Default(base.join("logs").join("server.log")));
        assert_eq!(level, log_file::Level::Info);

        let (_, dest, level) = parse_log(&["--config", "cfg"], Some("env/out.log"), Some("debug"));
        assert_eq!(dest, log_file::Destination::File(PathBuf::from("env/out.log")));
        assert_eq!(level, log_file::Level::Debug);

        let (_, dest, level) = parse_log(
            &["--config", "cfg", "--log-destination", "flag/out.log", "--log-level", "warn"],
            Some("env/out.log"),
            Some("debug"),
        );
        assert_eq!(dest, log_file::Destination::File(PathBuf::from("flag/out.log")));
        assert_eq!(level, log_file::Level::Warn);

        let (_, dest, _) = parse_log(&["--config", "cfg"], Some("stdout"), None);
        assert_eq!(dest, log_file::Destination::Stdout);

        let (_, dest, _) = parse_log(&["--config", "cfg", "--log-destination", "stdout"], Some("env/out.log"), None);
        assert_eq!(dest, log_file::Destination::Stdout);

        let (base, dest, _) = parse_log(&["--config", "cfg", "--log-destination", ""], Some("env/out.log"), None);
        assert_eq!(dest, log_file::Destination::Default(base.join("logs").join("server.log")));
    }
}
