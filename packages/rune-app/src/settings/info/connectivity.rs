//! Server connectivity card and network address helpers for Settings -> Info.
use super::{row, value_text};
use crate::strings::t;
use rune::{El, col, text};
use rune_theme_codenomad::{Space, TextRole, layout::Layout, settings as chrome};
use serde_json::Value;

pub(super) fn connectivity(value: &Value) -> El {
    let host = value_text(&value["host"]);
    let addresses = addresses(value);
    let mut rows = vec![
        row("settings.info.server.os", server_os(value)),
        row(
            "settings.info.server.arch",
            value_text(&value["system"]["arch"]),
        ),
        row(
            "remoteAccess.sections.listeningMode.label",
            Some(t(listening_mode(value))),
        ),
        row("settings.info.connectivity.host", host),
        row(
            "settings.info.connectivity.localListener",
            value_text(&value["localUrl"]),
        ),
    ];
    if let Some(url) = value_text(&value["remoteUrl"]) {
        rows.push(row("settings.info.connectivity.remoteListener", Some(url)));
    }
    rows.push(row(
        "settings.info.server.root",
        value_text(&value["workspaceRoot"]),
    ));
    let mut block = col()
        .full_width()
        .separate(Space::Sm)
        .child(chrome::divided_rows(rows))
        .child(chrome::card_title(t(
            "remoteAccess.sections.addresses.label",
        )));
    if addresses.is_empty() {
        block = block.child(rune_theme_codenomad::feedback::empty_box(t(
            "remoteAccess.addresses.none",
        )));
    } else {
        block = block.child(chrome::divided_rows(
            addresses
                .into_iter()
                .map(|(label, url)| chrome::info_row(&label, &url, false)),
        ));
    }
    block.child(
        text(t("settings.info.connectivity.disclaimer"))
            .text_role(TextRole::Small)
            .wrap(),
    )
}

pub(super) fn server_os(value: &Value) -> Option<&str> {
    value_text(&value["system"]["name"]).or_else(|| match value["system"]["platform"].as_str() {
        Some("win32") => Some("Windows"),
        Some("darwin") => Some("macOS"),
        Some("linux") => Some("Linux"),
        _ => value_text(&value["system"]["platform"]),
    })
}

fn normalize_host(host: &str) -> &str {
    host.trim().trim_matches(['[', ']'])
}

fn wildcard(host: &str) -> bool {
    normalize_host(host)
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
}

pub(super) fn listening_mode(value: &Value) -> &'static str {
    if value["host"].as_str().is_some_and(wildcard) {
        return "settings.info.connectivity.mode.all";
    }
    match value["listeningMode"].as_str() {
        Some("all" | "specific") => "settings.info.connectivity.mode.specific",
        _ => "settings.info.connectivity.mode.local",
    }
}

pub(super) fn addresses(value: &Value) -> Vec<(String, String)> {
    let Some(host) = value_text(&value["host"]) else {
        return Vec::new();
    };
    value["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .take(128)
        .filter_map(|address| {
            let ip = value_text(&address["ip"])?;
            if !wildcard(host) && !normalize_host(host).eq_ignore_ascii_case(normalize_host(ip)) {
                return None;
            }
            let family = value_text(&address["family"])?;
            let scope = match address["scope"].as_str() {
                Some("external") => "remoteAccess.address.scope.network",
                Some("internal") => "remoteAccess.address.scope.internal",
                _ => "remoteAccess.address.scope.loopback",
            };
            let url = codenomad_client::settings::info::listener_origin(value_text(
                &address["remoteUrl"],
            )?)?;
            Some((format!("{} · {}", family.to_uppercase(), t(scope)), url))
        })
        .collect()
}
