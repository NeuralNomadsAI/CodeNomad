use codenomad_tls_pin::TlsPin;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::id_ok;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    id: String,
    base_url: String,
    #[serde(default)]
    skip_tls_verify: bool,
    tls_pin: Option<TlsPin>,
    ssh: Option<Ssh>,
}

#[derive(Deserialize)]
pub(super) struct Ssh {
    pub(super) host: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Destination {
    pub(super) origin: Url,
    pub(super) skip: bool,
    pub(super) tls_pin: Option<TlsPin>,
    pub(super) ssh: Option<String>,
}

impl Destination {
    pub(super) fn scope(&self) -> String {
        let origin = self.origin.origin().ascii_serialization();
        self.ssh.as_ref().map_or_else(|| origin.clone(), |host| format!("ssh:{host}|{origin}"))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Secret {
    #[serde(skip)]
    None,
    Device {
        cookie: String,
    },
    Session {
        cookie: String,
    },
    Password {
        username: String,
        password: String,
        cookie: Option<String>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Credential {
    pub(super) origin: String,
    #[serde(default)]
    pub(super) skip_tls_verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tls_pin: Option<TlsPin>,
    /// The server's public key, learned from the pinned leaf: later certificates of that key match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tls_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ssh_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) legacy_identity: bool,
    pub(super) secret: Secret,
}

impl Credential {
    pub(super) fn anonymous(dest: &Destination) -> Self {
        Self {
            origin: dest.scope(),
            skip_tls_verify: dest.skip,
            tls_pin: dest.tls_pin.clone(),
            tls_key: None,
            server_id: None,
            ssh_key: None,
            legacy_identity: false,
            secret: Secret::None,
        }
    }

    pub(super) fn unbound_ssh(&self, dest: &Destination) -> bool {
        dest.ssh.is_some() && self.server_id.is_none() && !matches!(self.secret, Secret::None)
    }

    pub(super) fn cookie(&self) -> Option<String> {
        match &self.secret {
            Secret::None => None,
            Secret::Device { cookie } | Secret::Session { cookie } => Some(cookie.clone()),
            Secret::Password { cookie, .. } => cookie.clone(),
        }
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        let secret = match &self.secret {
            Secret::None => Value::Null,
            Secret::Password { username, password, .. } => json!(["password", username, password]),
            _ => serde_json::to_value(&self.secret).unwrap(),
        };
        Sha256::digest(json!([self.origin, self.skip_tls_verify, self.tls_pin, secret]).to_string()).into()
    }

    fn matches(&self, dest: &Destination) -> bool {
        self.origin == dest.scope() && self.skip_tls_verify == dest.skip && self.tls_pin == dest.tls_pin
    }
}

pub(super) use crate::settings::remote_servers::normalize_origin as normalize;

pub(super) fn saved_origin(app: &crate::App, id: &str) -> Option<Destination> {
    if !id_ok(id) {
        return None;
    }
    destination(&app.settings.private_state_owner("ui").ok()?, id)
}

/// [`saved_origin`] with the server key already learned for it, to open a connection.
pub(super) fn connecting_origin(app: &crate::App, id: &str) -> Option<Destination> {
    let dest = saved_origin(app, id)?;
    if let Some(pin) = &dest.tls_pin {
        recall_key(app, Some(id), pin);
    }
    Some(dest)
}

/// Gives `pin` the server key already learned for it, by the record of the server `id` before any
/// other of the same pin.
pub(super) fn recall_key(app: &crate::App, id: Option<&str>, pin: &TlsPin) {
    let Ok(stored) = read_credential_file(app) else { return };
    let Some(servers) = stored["servers"].as_object() else { return };
    let records = id.and_then(|id| servers.get(id)).into_iter().chain(servers.values());
    // The first usable key stays.
    for record in records.filter(|record| record["tlsPin"] == pin.as_str()) {
        if let Some(key) = record["tlsKey"].as_str() {
            pin.learn(key);
        }
    }
}

/// Stores the key a verified connection taught beside the pin of an already saved server, when the
/// stored one differs.
pub(super) fn remember_key(app: &crate::App, id: &str, dest: &Destination) {
    let Some(pin) = &dest.tls_pin else { return };
    let Some(key) = pin.key() else { return };
    let _locked = app.previews.owners.credentials.lock().unwrap();
    let Ok(mut stored) = read_credential_file(app) else { return };
    let Some(record) = stored["servers"].get_mut(id) else { return };
    if record["tlsPin"] != pin.as_str() || record["tlsKey"] == key.as_str() {
        return;
    }
    record["tlsKey"] = json!(key);
    let _ = crate::fs_util::private_io::write_private(&credentials_path(app), stored.to_string().as_bytes());
}

pub(super) fn destination(ui: &serde_json::Map<String, Value>, id: &str) -> Option<Destination> {
    let p = ui
        .get("remoteServers")?
        .as_array()?
        .iter()
        .filter_map(|v| serde_json::from_value::<Profile>(v.clone()).ok())
        .find(|p| p.id == id)?;
    let origin = normalize(&p.base_url)?;
    if p.tls_pin.is_some() && (origin.scheme() != "https" || p.skip_tls_verify) {
        return None;
    }
    Some(Destination { origin, skip: p.skip_tls_verify, tls_pin: p.tls_pin, ssh: p.ssh.map(|ssh| ssh.host) })
}

pub(super) fn profile(app: &crate::App, id: &str) -> Option<(Destination, Credential)> {
    let dest = saved_origin(app, id)?;
    let saved = read_credential_file(app).ok();
    let credential = saved
        .as_ref()
        .and_then(|value| value["servers"].get(id))
        .and_then(|value| serde_json::from_value::<Credential>(value.clone()).ok())
        .filter(|value| value.matches(&dest));
    let credential = credential.unwrap_or_else(|| Credential::anonymous(&dest));
    Some((dest, credential))
}

pub(super) fn credentials_path(app: &crate::App) -> std::path::PathBuf {
    app.settings.location.base.join("remote-server-credentials.json")
}

pub(super) fn read_credential_file(app: &crate::App) -> Result<Value, ()> {
    use std::io::Read;
    let path = credentials_path(app);
    let file = std::fs::File::open(path).map_err(|_| ())?;
    let mut input = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut input).map_err(|_| ())?;
    if input.len() > 1024 * 1024 {
        return Err(());
    }
    let v: Value = serde_json::from_slice(&input).map_err(|_| ())?;
    if !v["servers"].is_object() {
        return Err(());
    }
    Ok(v)
}

pub(super) fn erase_credential(app: &crate::App, id: &str, identity: Option<&[u8; 32]>) -> Result<(), ()> {
    let _locked = app.previews.owners.credentials.lock().unwrap();
    let file = credentials_path(app);
    if std::fs::symlink_metadata(&file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(());
    }
    let mut stored = read_credential_file(app)?;
    let servers = stored["servers"].as_object_mut().unwrap();
    let matching = identity.is_none_or(|expected| {
        servers.get(id).is_some_and(|v| {
            serde_json::from_value::<Credential>(v.clone()).is_ok_and(|credential| &credential.digest() == expected)
        })
    });
    if matching && servers.remove(id).is_some() {
        crate::fs_util::private_io::write_private(&file, stored.to_string().as_bytes()).map_err(|_| ())?;
    }
    Ok(())
}

pub(super) fn prune_credentials(app: &crate::App) {
    let _locked = app.previews.owners.credentials.lock().unwrap();
    let Ok(mut stored) = read_credential_file(app) else { return };
    let Ok(ui) = app.settings.private_state_owner("ui") else { return };
    let Some(servers) = stored["servers"].as_object_mut() else { return };
    let before = servers.len();
    servers.retain(|id, raw| {
        let Ok(value) = serde_json::from_value::<Credential>(raw.clone()) else { return true };
        destination(&ui, id).is_some_and(|dest| value.matches(&dest))
    });
    if servers.len() != before {
        let _ = crate::fs_util::private_io::write_private(&credentials_path(app), stored.to_string().as_bytes());
    }
}
