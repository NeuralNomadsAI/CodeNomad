use super::{Backend, read_json_limited};
use crate::history::Result;
use crate::http::{Http, client_id, endpoint};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthStatus {
    pub authenticated: bool,
    pub pairing_required: bool,
}

impl Backend {
    pub async fn connect(address: &str, password: &str) -> Result<Self> {
        Self::connect_with_bootstrap(address, password, None).await
    }

    /// Establish the managed child server cookie without storing its one-use token.
    pub async fn connect_with_bootstrap(
        address: &str,
        password: &str,
        bootstrap_token: Option<&str>,
    ) -> Result<Self> {
        let backend = Self::unauthenticated(address)?;
        backend.authenticate(password, bootstrap_token).await?;
        Ok(backend)
    }

    /// Establish a loopback connection seeded with a renewed managed-session cookie.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_session_cookie(
        address: &str,
        cookie_name: &str,
        session_id: &str,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_session_cookie(address, cookie_name, session_id)?,
            base: crate::http::loopback_endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    /// Establish a Remote Control connection seeded with a persisted paired-device cookie.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_device_cookie(address: &str, token: &str) -> Result<Self> {
        Self::connect_with_pinned_device_cookie(address, token, None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_with_pinned_device_cookie(
        address: &str,
        token: &str,
        tls_pin: Option<&crate::pairing::TlsPin>,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_device_cookie(address, token, tls_pin)?,
            base: crate::http::https_endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub fn connect_with_device_cookie_for_loopback_test(
        loopback_base: &str,
        origin: &str,
        token: &str,
    ) -> Result<Self> {
        Ok(Self {
            client: Http::with_device_cookie_for_loopback_test(loopback_base, origin, token)?,
            base: crate::http::loopback_endpoint(loopback_base)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    /// Exchange a single-use HTTPS Remote Control pairing link for a paired device session.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn pair(
        link: &crate::pairing::PairingLink,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        if !link.base.starts_with("https://") {
            return Err(crate::pairing::PairingError::InsecureTransport);
        }
        Self::pair_at(link, &link.base, false).await
    }

    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub async fn pair_loopback(
        link: &crate::pairing::PairingLink,
        loopback_base: &str,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        let base = crate::http::loopback_endpoint(loopback_base)
            .map_err(|_| crate::pairing::PairingError::Unreachable)?;
        Self::pair_at(link, &base, true).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn pair_at(
        link: &crate::pairing::PairingLink,
        base: &str,
        loopback_test: bool,
    ) -> std::result::Result<crate::pairing::PairedConnection, crate::pairing::PairingError> {
        use crate::pairing::{PAIR_EXCHANGE_PATH, PairedConnection, PairingError};
        let origin = &link.origin;
        let builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        let tls_pin = link.tls_pin.as_ref();
        let client = crate::http::with_tls_pin(builder, tls_pin)
            .build()
            .map_err(|_| PairingError::Unreachable)?;
        let url = format!("{}{}", base.trim_end_matches('/'), PAIR_EXCHANGE_PATH);
        let mut body = json!({ "code": link.code() });
        if let Some(name) = crate::pairing::native_device_name() {
            body["deviceName"] = json!(name);
        }
        let response = client
            .post(url)
            .timeout(crate::http::REQUEST_TIMEOUT)
            .header(reqwest::header::ORIGIN, origin.as_str())
            .header(
                reqwest::header::USER_AGENT,
                crate::pairing::native_user_agent(),
            )
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                if crate::pairing::is_pin_mismatch(&error) {
                    PairingError::PinMismatch
                } else {
                    PairingError::Unreachable
                }
            })?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::TOO_MANY_REQUESTS => return Err(PairingError::RateLimited),
            reqwest::StatusCode::UNAUTHORIZED => return Err(PairingError::InvalidOrExpired),
            reqwest::StatusCode::CONFLICT => {
                let body = read_json_limited(response, 4096).await.ok();
                return Err(
                    if body.is_some_and(|body| body["code"] == "invitation_full") {
                        PairingError::Full
                    } else {
                        PairingError::Unreachable
                    },
                );
            }
            reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::NOT_FOUND
            | reqwest::StatusCode::METHOD_NOT_ALLOWED
            | reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(PairingError::Unavailable),
            _ => return Err(PairingError::Unreachable),
        }
        let token = crate::pairing::extract_device_cookie(response.headers())
            .ok_or(PairingError::InvalidResponse)?;
        let backend = if loopback_test {
            #[cfg(any(test, feature = "test-support"))]
            {
                Self::connect_with_device_cookie_for_loopback_test(base, origin, &token)
                    .map_err(|_| PairingError::InvalidResponse)?
            }
            #[cfg(not(any(test, feature = "test-support")))]
            {
                return Err(PairingError::InsecureTransport);
            }
        } else {
            Self::connect_with_pinned_device_cookie(base, &token, tls_pin)
                .map_err(|_| PairingError::InvalidResponse)?
        };
        Ok(PairedConnection::new(
            backend,
            origin.clone(),
            token,
            tls_pin.cloned(),
        ))
    }

    /// Extract a loopback session cookie value for local desktop second-window handoff.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn session_cookie(&self, name: &str) -> Option<String> {
        self.client.session_cookie(&self.base, name)
    }

    pub fn unauthenticated(address: &str) -> Result<Self> {
        Ok(Self {
            client: Http::for_endpoint(address)?,
            base: endpoint(address)?,
            workspace: String::new(),
            session: String::new(),
            session_directory: None,
            client_id: client_id()?,
            fresh_mode: false,
        })
    }

    pub async fn authenticate(&self, password: &str, bootstrap_token: Option<&str>) -> Result<()> {
        let base = &self.base;
        let client = &self.client;
        if let Some(token) = bootstrap_token.filter(|v| !v.is_empty()) {
            client
                .post(format!("{base}api/auth/token"))
                .json(&json!({"token":token}))
                .send()
                .await?
                .error_for_status()?;
        }
        if !password.is_empty() {
            self.sign_in("codenomad", password).await?;
        }
        Ok(())
    }

    pub async fn sign_in(&self, username: &str, password: &str) -> Result<()> {
        self.client
            .post(format!("{}api/auth/login", self.base))
            .json(&json!({"username":username,"password":password}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn auth_status_details(&self) -> Result<AuthStatus> {
        let request = self
            .client
            .get(format!("{}api/auth/status", self.base))
            .timeout(std::time::Duration::from_secs(5));
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request.send().await?.error_for_status()?;
        let body = read_json_limited(response, 4096).await?;
        let authenticated = body["authenticated"]
            .as_bool()
            .ok_or("Invalid authentication status")?;
        let pairing_required = body["pairingRequired"].as_bool().unwrap_or(false);
        Ok(AuthStatus {
            authenticated,
            pairing_required,
        })
    }

    pub async fn authentication_status(&self) -> Result<bool> {
        Ok(self.auth_status_details().await?.authenticated)
    }
}
