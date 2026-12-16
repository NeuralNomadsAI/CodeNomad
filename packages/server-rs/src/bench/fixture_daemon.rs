use std::{io::Read, path::Path};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Deserialize)]
struct Proof {
    id: Uuid,
    secret: Uuid,
}

pub(super) async fn attest() -> Result<(reqwest::Url, String), Box<dyn std::error::Error>> {
    let proof = std::env::var_os("CNRS_FIXTURE_PROOF").ok_or("Missing fixture daemon proof")?;
    let path = super::fixture_opencode_path(Path::new(&proof)).ok_or("Fixture daemon proof is outside its root")?;
    if !path.is_file() {
        return Err("Fixture daemon proof must be a regular file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?.take(1025).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 {
        return Err("Fixture daemon proof is too large".into());
    }
    let Proof { id, secret } = serde_json::from_slice(&bytes)?;
    let challenge = Uuid::new_v4();
    let expected = format!("{:x}", Sha256::digest(format!("{secret}:{challenge}")));
    let origin = std::env::var("CNRS_FIXTURE_URL")?;
    let password = std::env::var("CNRS_FIXTURE_PASSWORD")?;
    if password.is_empty() {
        return Err("An explicit fixture password is required".into());
    }
    let url = reqwest::Url::parse(&origin)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("An explicit loopback HTTP fixture origin is required".into());
    }
    // Send no daemon credentials until the owned listener proves knowledge of the private nonce.
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()?
        .get(url.join(&format!("/__codenomad_fixture/{id}/{challenge}"))?)
        .send()
        .await?
        .error_for_status()?;
    let mut supplied = Vec::with_capacity(64);
    while let Some(chunk) = response.chunk().await? {
        if supplied.len() + chunk.len() > 64 {
            return Err("Fixture daemon did not prove ownership".into());
        }
        supplied.extend_from_slice(&chunk);
    }
    if supplied != expected.as_bytes() {
        return Err("Fixture daemon did not prove ownership".into());
    }
    let path = super::checked_fixture_path(&path)?;
    std::fs::remove_file(path.as_ref())?;
    Ok((url, password))
}
