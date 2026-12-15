//! Request and approve devices on a Remote Control tunnel or verified HTTPS origin.
use crate::{backend::Backend, settings::remote::Device};
use reqwest::{Response, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

const ROOT: &str = "/api/remote-control/device-requests";
pub const CAPABILITY: &str = "device-approval";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    Pending,
    Full,
    Expired,
    Incorrect,
    Limited,
    Refused,
    PinMismatch,
}

impl Error {
    pub fn message_key(self) -> &'static str {
        match self {
            Self::Unavailable => "remoteBrowse.pairingUnavailable",
            Self::Pending => "remoteControl.approval.pending",
            Self::Full => "remoteControl.approval.full",
            Self::Expired => "remoteControl.approval.expired",
            Self::Incorrect => "remoteControl.approval.incorrect",
            Self::Limited => "remoteBrowse.pairingRateLimited",
            Self::Refused => "remoteControl.approval.refused",
            Self::PinMismatch => "remoteBrowse.tlsPinMismatch",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub id: String,
    pub device: String,
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct Snapshot {
    pub pending: Option<Pending>,
    pub devices: Vec<Device>,
}

async fn decode<T: DeserializeOwned>(response: Response) -> Result<T, Error> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = futures_lite::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|_| Error::Unavailable)?;
        if bytes.len().saturating_add(chunk.len()) > 32 * 1024 {
            return Err(Error::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)
}

async fn checked(response: Response) -> Result<Response, Error> {
    match response.status() {
        StatusCode::OK | StatusCode::NO_CONTENT => Ok(response),
        StatusCode::GONE => Err(Error::Expired),
        StatusCode::TOO_MANY_REQUESTS => Err(Error::Limited),
        StatusCode::UNPROCESSABLE_ENTITY => Err(Error::Incorrect),
        StatusCode::CONFLICT => {
            let json: Value = decode(response).await?;
            Err(match json["code"].as_str() {
                Some("approval_full") => Error::Full,
                Some("approval_pending") => Error::Pending,
                _ => Error::Unavailable,
            })
        }
        _ => Err(Error::Unavailable),
    }
}

pub async fn snapshot(backend: &Backend) -> Result<Snapshot, Error> {
    let response = backend
        .client
        .get(format!("{}{ROOT}", backend.base.trim_end_matches('/')))
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    decode(checked(response).await?).await
}

pub async fn decide(backend: &Backend, id: &str, code: Option<&str>) -> Result<(), Error> {
    let body = match code {
        Some(code) => json!({"action":"approve", "id":id, "code":code}),
        None => json!({"action":"refuse", "id":id}),
    };
    let response = backend
        .client
        .post(format!(
            "{}{ROOT}/decision",
            backend.base.trim_end_matches('/')
        ))
        .json(&body)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    checked(response).await.map(drop)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct Request {
    origin: String,
    base: String,
    client: reqwest::Client,
    ticket: Ticket,
    tls_pin: Option<crate::pairing::TlsPin>,
}

#[cfg(not(target_arch = "wasm32"))]
fn transport_error(error: reqwest::Error) -> Error {
    if crate::pairing::is_pin_mismatch(&error) {
        Error::PinMismatch
    } else {
        Error::Unavailable
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum Approved {
    Device(String),
    SavedServer,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket {
    code: String,
    proof: String,
    expires_in: u64,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn https_origin(address: &str) -> Option<String> {
    let url = reqwest::Url::parse(address.trim()).ok()?;
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .trim_end_matches('.');
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host.starts_with("0.")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| {
            let ip = ip.to_canonical();
            ip.is_loopback() || ip.is_unspecified()
        });
    (url.scheme() == "https"
        && !local
        && url.username().is_empty()
        && url.password().is_none()
        && !crate::pairing::carries_credentials(address)
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| url.origin().ascii_serialization())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn client_http_device_approval_excludes_ineligible_zero_prefix_hosts() {
    assert!(https_origin("https://code.example.test").is_some());
    assert_eq!(https_origin("https://0.example.test"), None);
}

#[cfg(not(target_arch = "wasm32"))]
impl Request {
    pub async fn create(
        address: &str,
        tls_pin: Option<crate::pairing::TlsPin>,
    ) -> Result<Self, Error> {
        Self::create_request(address, false, None, tls_pin).await
    }

    pub async fn create_saved(
        address: &str,
        tls_pin: Option<crate::pairing::TlsPin>,
    ) -> Result<Self, Error> {
        Self::create_request(address, true, None, tls_pin).await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn create_saved_loopback(address: &str, base: &str) -> Result<Self, Error> {
        let base = crate::http::loopback_endpoint(base).map_err(|_| Error::Unavailable)?;
        Self::create_request(address, true, Some(base), None).await
    }

    async fn create_request(
        address: &str,
        saved: bool,
        base: Option<String>,
        tls_pin: Option<crate::pairing::TlsPin>,
    ) -> Result<Self, Error> {
        let origin = https_origin(address).ok_or(Error::Unavailable)?;
        let base = base.unwrap_or_else(|| origin.clone());
        let client = crate::http::with_tls_pin(reqwest::Client::builder(), tls_pin.as_ref())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(crate::pairing::native_user_agent())
            .timeout(crate::http::REQUEST_TIMEOUT)
            .build()
            .map_err(|_| Error::Unavailable)?;
        let request = client
            .post(format!("{}{ROOT}", base.trim_end_matches('/')))
            .header(reqwest::header::ORIGIN, &origin);
        let request = if saved {
            request.header("x-codenomad-device-request", "saved-server")
        } else {
            request
        };
        let request = if let Some(name) = crate::pairing::native_device_name() {
            request.json(&json!({ "deviceName": name }))
        } else {
            request
        };
        let response = request.send().await.map_err(transport_error)?;
        let ticket: Ticket = decode(checked(response).await?).await?;
        if ticket.code.len() != 6
            || !ticket
                .code
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || ticket.proof.len() != if saved { 32 } else { 43 }
            || !ticket
                .proof
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !(1..=300).contains(&ticket.expires_in)
        {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            origin,
            base,
            client,
            ticket,
            tls_pin,
        })
    }

    pub fn code(&self) -> &str {
        &self.ticket.code
    }

    pub async fn cancel(&self) -> Result<(), Error> {
        let response = self
            .client
            .post(format!("{}{ROOT}/cancel", self.base.trim_end_matches('/')))
            .header(reqwest::header::ORIGIN, &self.origin)
            .json(&json!({"proof":self.ticket.proof}))
            .send()
            .await
            .map_err(transport_error)?;
        checked(response).await.map(drop)
    }

    pub async fn wait(
        self,
        capacity: impl Fn(bool),
    ) -> Result<crate::pairing::PairedConnection, Error> {
        let Approved::Device(token) = self.poll(capacity).await? else {
            return Err(Error::Unavailable);
        };
        let backend =
            Backend::connect_with_pinned_device_cookie(&self.origin, &token, self.tls_pin.as_ref())
                .map_err(|_| Error::Unavailable)?;
        Ok(crate::pairing::PairedConnection::new(
            backend,
            self.origin,
            token,
            self.tls_pin,
        ))
    }

    /// The home server redeems this link using its usual saved-server pairing exchange.
    pub async fn wait_saved(self, capacity: impl Fn(bool)) -> Result<String, Error> {
        let Approved::SavedServer = self.poll(capacity).await? else {
            return Err(Error::Unavailable);
        };
        let mut link = format!("{}/remote-pair#{}", self.origin, self.ticket.proof);
        if let Some(pin) = &self.tls_pin {
            link.push_str(codenomad_tls_pin::PAIRING_PIN_SEPARATOR);
            link.push_str(pin.as_str());
        }
        Ok(link)
    }

    async fn poll(&self, capacity: impl Fn(bool)) -> Result<Approved, Error> {
        use std::time::{Duration, Instant};
        let until = Instant::now() + Duration::from_secs(self.ticket.expires_in);
        let mut last_error = None;
        loop {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(last_error.unwrap_or(Error::Expired));
            }
            let response = self
                .client
                .post(format!("{}{ROOT}/claim", self.base.trim_end_matches('/')))
                .header(reqwest::header::ORIGIN, &self.origin)
                .timeout(remaining.min(crate::http::REQUEST_TIMEOUT))
                .json(&json!({"proof":self.ticket.proof}))
                .send()
                .await;
            if let Err(error) = &response
                && crate::pairing::is_pin_mismatch(error)
            {
                return Err(Error::PinMismatch);
            }
            if let Ok(response) = response {
                let retry_unavailable = response.status() == StatusCode::SERVICE_UNAVAILABLE;
                let response = match checked(response).await {
                    Ok(response) => response,
                    Err(error) if retry_unavailable || error == Error::Full => {
                        capacity(error == Error::Full);
                        last_error = Some(error);
                        crate::runtime::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                capacity(false);
                last_error = None;
                let token = crate::pairing::extract_device_cookie(response.headers());
                match decode::<Value>(response).await?["state"].as_str() {
                    Some("pending") => {}
                    Some("refused") => return Err(Error::Refused),
                    Some("approved") => {
                        return token.map(Approved::Device).ok_or(Error::Unavailable);
                    }
                    Some("approvedForServer") if token.is_none() => {
                        return Ok(Approved::SavedServer);
                    }
                    _ => return Err(Error::Unavailable),
                }
            }
            crate::runtime::sleep(Duration::from_secs(2)).await;
        }
    }
}
