//! Bootstrap token, reusable `--desktop-daemon` attach token, and local auth HTML pages.
use std::path::PathBuf;

use axum::{
    Extension, Json,
    extract::State,
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;

use super::{Auth, Principal, TOKEN_TTL, found, random_id};
use crate::{Error, Shared, error};

pub const SHUTDOWN_PATH: &str = "/api/host/shutdown";
pub const SHUTDOWN_TOKEN_HEADER: &str = "x-codenomad-shutdown-token";

pub(super) struct AttachToken {
    secret: String,
    runtime_path: PathBuf,
}

impl Auth {
    /// Generates and registers a reusable loopback attach secret tied to `<data>/runtime.json`.
    pub fn install_attach_token(&self, runtime_path: PathBuf) -> Result<Option<String>, String> {
        if self.settings.skip {
            return Ok(None);
        }
        let credentials = self.credentials.lock().unwrap();
        if credentials.current.is_some() || self.settings.file.as_ref().is_some_and(|file| file.exists()) {
            return Ok(None);
        }
        let secret = random_id().ok_or("Secure random source unavailable")?;
        *self.attach_token.lock().unwrap() = Some(AttachToken { secret: secret.clone(), runtime_path });
        Ok(Some(secret))
    }

    pub fn clear_attach_token(&self) {
        *self.attach_token.lock().unwrap() = None;
    }

    /// Generates and registers a distinct loopback-only shutdown secret tied to
    /// `<data>/runtime.json`. Remains valid even when a user password protects the server, and
    /// authorizes only `POST /api/host/shutdown`.
    pub fn install_shutdown_token(&self, runtime_path: PathBuf) -> Result<String, String> {
        let secret = random_id().ok_or("Secure random source unavailable")?;
        *self.shutdown_token.lock().unwrap() = Some(AttachToken { secret: secret.clone(), runtime_path });
        Ok(secret)
    }

    pub fn clear_shutdown_token(&self) {
        *self.shutdown_token.lock().unwrap() = None;
    }

    pub fn verify_shutdown_token(&self, supplied: &str) -> bool {
        if supplied.is_empty() {
            return false;
        }
        let slot = self.shutdown_token.lock().unwrap();
        slot.as_ref().is_some_and(|token| {
            token.runtime_path.is_file() && bool::from(token.secret.as_bytes().ct_eq(supplied.as_bytes()))
        })
    }

    pub(super) fn has_attach_token(&self) -> bool {
        self.attach_token.lock().unwrap().is_some()
    }

    /// Exchanges a reusable `--desktop-daemon` attach secret for a new session while the private
    /// runtime record still exists and no user password is configured.
    fn exchange_attach_token(&self, supplied: &str) -> Result<Option<String>, Error> {
        if self.settings.skip {
            return Ok(None);
        }
        let credentials = self.credentials.lock().unwrap();
        if credentials.current.is_some() || self.settings.file.as_ref().is_some_and(|file| file.exists()) {
            return Ok(None);
        }
        let matched = {
            let slot = self.attach_token.lock().unwrap();
            slot.as_ref().is_some_and(|attach| {
                attach.runtime_path.is_file() && bool::from(attach.secret.as_bytes().ct_eq(supplied.as_bytes()))
            })
        };
        if !matched {
            return Ok(None);
        }
        let mut state = self.sessions.lock().unwrap();
        self.insert_session(&mut state, self.settings.username.clone()).map(Some)
    }
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
}

/// `POST /api/auth/token`: exchanges either the one-time bootstrap token (within a minute) or a
/// reusable `--desktop-daemon` attach token (while `runtime.json` exists and no password is set).
pub async fn token(
    State(app): State<Shared>,
    payload: Result<Json<Token>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if app.auth.settings.skip || (!app.auth.settings.token && !app.auth.has_attach_token()) {
        return error(Status::NOT_FOUND, "Not found").into_response();
    }
    let token = match payload {
        Ok(Json(Token { token })) if !token.is_empty() => token,
        _ => return error(Status::BAD_REQUEST, "Invalid token body").into_response(),
    };
    let bootstrap_accepted = if app.auth.settings.token {
        let mut slot = app.auth.token.lock().unwrap();
        let valid = slot.as_ref().is_some_and(|(expected, issued)| {
            issued.elapsed() <= TOKEN_TTL && bool::from(expected.as_bytes().ct_eq(token.as_bytes()))
        });
        if valid {
            slot.take();
        }
        valid
    } else {
        false
    };
    if bootstrap_accepted {
        return match app.auth.open_bootstrap_session() {
            Ok(id) => {
                ([(header::SET_COOKIE, app.auth.issued_session_cookie(&id))], Json(json!({"ok":true}))).into_response()
            }
            Err(e) => e.into_response(),
        };
    }
    match app.auth.exchange_attach_token(&token) {
        Ok(Some(id)) => {
            ([(header::SET_COOKIE, app.auth.issued_session_cookie(&id))], Json(json!({"ok":true}))).into_response()
        }
        Ok(None) => error(Status::UNAUTHORIZED, "Invalid token").into_response(),
        Err(e) => e.into_response(),
    }
}

const NO_STORE: [(header::HeaderName, &str); 3] =
    [(header::CACHE_CONTROL, "no-store"), (header::PRAGMA, "no-cache"), (header::EXPIRES, "0")];

/// `/login`: the reference page with the configured user name, or `/` once signed in.
pub async fn login_page(State(app): State<Shared>, Extension(principal): Extension<Option<Principal>>) -> Response {
    if principal.is_some() {
        return found("/");
    }
    let name =
        app.auth.identity().0.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let page = include_str!("pages/login.html").replace("{{DEFAULT_USERNAME}}", &name);
    (NO_STORE, [(header::CONTENT_TYPE, "text/html")], page).into_response()
}

pub async fn token_page(State(app): State<Shared>) -> Response {
    if !app.auth.settings.token || app.auth.settings.skip {
        return error(Status::NOT_FOUND, "Not found").into_response();
    }
    let page = include_str!("pages/token.html");
    (NO_STORE, [(header::CONTENT_TYPE, "text/html")], page).into_response()
}
