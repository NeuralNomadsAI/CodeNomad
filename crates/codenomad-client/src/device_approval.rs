//! Device approval on an authenticated Remote Control tunnel or its public pairing page.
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
pub struct Request {
    origin: String,
    client: reqwest::Client,
    ticket: Ticket,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket {
    code: String,
    proof: String,
    expires_in: u64,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn https_origin(address: &str) -> Option<String> {
    let url = reqwest::Url::parse(address.trim()).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && !crate::pairing::carries_credentials(address)
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| url.origin().ascii_serialization())
}

#[cfg(not(target_arch = "wasm32"))]
impl Request {
    pub async fn create(address: &str) -> Result<Self, Error> {
        let origin = https_origin(address).ok_or(Error::Unavailable)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(crate::pairing::native_user_agent())
            .timeout(crate::http::REQUEST_TIMEOUT)
            .build()
            .map_err(|_| Error::Unavailable)?;
        let response = client
            .post(format!("{origin}{ROOT}"))
            .header(reqwest::header::ORIGIN, &origin)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let ticket: Ticket = decode(checked(response).await?).await?;
        if ticket.code.len() != 6
            || !ticket
                .code
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || !crate::pairing::is_valid_device_credential(&ticket.proof)
            || !(1..=300).contains(&ticket.expires_in)
        {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            origin,
            client,
            ticket,
        })
    }

    pub fn code(&self) -> &str {
        &self.ticket.code
    }

    pub async fn wait(self) -> Result<crate::pairing::PairedConnection, Error> {
        using_poll(self).await
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn using_poll(request: Request) -> Result<crate::pairing::PairedConnection, Error> {
    use std::time::{Duration, Instant};
    let until = Instant::now() + Duration::from_secs(request.ticket.expires_in);
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Expired);
        }
        let response = request
            .client
            .post(format!("{}{ROOT}/claim", request.origin))
            .header(reqwest::header::ORIGIN, &request.origin)
            .timeout(remaining.min(crate::http::REQUEST_TIMEOUT))
            .json(&json!({"proof":request.ticket.proof}))
            .send()
            .await;
        if let Ok(response) = response {
            let response = checked(response).await?;
            let token = crate::pairing::extract_device_cookie(response.headers());
            match decode::<Value>(response).await?["state"].as_str() {
                Some("pending") => {}
                Some("refused") => return Err(Error::Refused),
                Some("approved") => {
                    let token = token.ok_or(Error::Unavailable)?;
                    let backend = Backend::connect_with_device_cookie(&request.origin, &token)
                        .map_err(|_| Error::Unavailable)?;
                    return Ok(crate::pairing::PairedConnection::new(
                        backend,
                        request.origin,
                        token,
                    ));
                }
                _ => return Err(Error::Unavailable),
            }
        }
        crate::runtime::sleep(Duration::from_secs(2)).await;
    }
}
