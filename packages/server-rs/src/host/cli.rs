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

const OPTIONS: [(&str, Kind, &str); 30] = [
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
    ("desktop-daemon", Flag, ""),
    ("start-opencode-on-boot", Flag, ""),
    ("upgrade", Optional, ""),
];

pub enum Command {
    Serve(Box<Launch>),
    ServeFromConfig(Box<Launch>),
    Pair(Location, Operation),
    /// `--remove-login-entry <folder>`: the desktop app deleted that configuration folder.
    RemoveLoginEntry(PathBuf),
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
            "--remove-login-entry" if !pair => {
                let folder = rest.next().ok_or_else(|| format!("option '{arg} <value>' argument missing"))?;
                return Ok(Command::RemoveLoginEntry(folder.into()));
            }
            _ => {}
        }
        let unknown = || format!("unknown option '{arg}'");
        let body = arg.strip_prefix("--").ok_or_else(unknown)?;
        let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v.to_owned())));
        let pair_options = [
            ("config", Value, "CLI_CONFIG"),
            ("address", Value, ""),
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
    // Choosing the HTTP port is a request for HTTP; an explicit `--http=false` still wins.
    let http = if explicit("http") { enabled("http", "false") } else { explicit("http-port") };
    let https = enabled("https", "true");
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

    let desktop_daemon = flag("desktop-daemon")?;
    let desktop_managed = native_parent || desktop_daemon;
    let host_override = value("host");
    let from_config =
        desktop_managed && https && given.contains_key("host-from-config") && !host_locked && host_override.is_none();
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
    let http_ip = if http && !https && !desktop_managed { ip } else { loopback };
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
        managed_local: desktop_managed,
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
        desktop_daemon,
        start_opencode_on_boot: flag("start-opencode-on-boot")?,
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
        desktop_daemon: false,
        start_opencode_on_boot: false,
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
    let address = value("address")
        .map(|raw| {
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned()).ok_or("--address requires an HTTPS address or host")
        })
        .transpose()?;
    if address.is_some()
        && (has("invite")
            || has("invites")
            || has("revoke-invite")
            || has("name")
            || has("days")
            || has("with-devices"))
    {
        return Err("--address cannot be used with invitation options".into());
    }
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
            None if !has("with-devices") => Ok(if list { Operation::Invites } else { Operation::Pair { address } }),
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
        "Usage: codenomad-rs [serve] [options]\n       codenomad-rs pair [--address <address>] [--config <path>]\n       codenomad-rs pair --invite --name <label> [--days N] [--config <path>]\n       codenomad-rs pair --invites [--config <path>]\n       codenomad-rs pair --revoke-invite <name> [--with-devices] [--config <path>]\n\nOptions:\n  -v, --version\n  -h, --help\n",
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
mod tests;
