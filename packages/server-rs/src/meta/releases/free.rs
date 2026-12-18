//! Free release sources (github.com without the api.github.com quota): the `releases/latest`
//! redirect and status-only release-asset probes. Every miss falls back silently to the API path.

use std::time::Duration;

use reqwest::{
    Client, Url,
    redirect::{Attempt, Policy},
};

pub(super) const CONNECT_BUDGET: Duration = Duration::from_secs(5);
pub(super) const TOTAL_BUDGET: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;

pub(super) struct FreeSources {
    client: Client,
    download: Url,
    allow_http: bool,
}

impl FreeSources {
    /// `api_base` is the monitor's API base (https://api.github.com/ or an http fixture base).
    /// The download base is derived: the base itself when http, else https://github.com/.
    pub(super) fn new(api_base: &Url) -> Result<Self, ()> {
        let allow_http = api_base.scheme() == "http";
        let download = if allow_http {
            api_base.clone()
        } else if api_base.scheme() == "https" {
            Url::parse("https://github.com/").map_err(|_| ())?
        } else {
            return Err(());
        };
        let mut builder = Client::builder().connect_timeout(CONNECT_BUDGET).timeout(TOTAL_BUDGET).redirect(
            Policy::custom(move |attempt: Attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else {
                    let url = attempt.url();
                    let scheme = url.scheme();
                    if !(scheme == "https" || (allow_http && scheme == "http"))
                        || !url.username().is_empty()
                        || url.password().is_some()
                    {
                        attempt.error("unvalidated redirect target")
                    } else {
                        attempt.follow()
                    }
                }
            }),
        );
        if allow_http {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|_| ())?;
        Ok(Self { client, download, allow_http })
    }

    /// `{download}/{owner}/{repo}/…` request URL, None when the base cannot host path segments.
    fn url(&self, repo: &str, tail: &[&str]) -> Option<Url> {
        let mut url = self.download.clone();
        url.path_segments_mut().ok()?.clear().extend(repo.split('/')).extend(tail.iter().copied());
        Some(url)
    }

    /// Tag from GET {download}/{owner}/{repo}/releases/latest (redirects followed, final
    /// URL strictly validated) — None on any miss.
    pub(super) async fn stable_redirect_tag(&self, repo: &str) -> Option<String> {
        let url = self.url(repo, &["releases", "latest"])?;
        let response = self.client.get(url).send().await.ok()?;
        // Status-only: the redirect's final URL is the signal; the body is never read.
        let final_url = response.url();
        let tag = final_url.path().strip_prefix(&format!("/{}/releases/tag/", repo))?;
        // Scheme https, or http only when the download base is http; host must equal the
        // download base's. Query and fragment are ignored. Percent-escaped tags are refused:
        // rune tags never need escaping and an escaped tag would not round-trip into the offer.
        let scheme = final_url.scheme();
        let valid = (scheme == "https" || (self.allow_http && scheme == "http"))
            && final_url.host_str() == self.download.host_str()
            && !tag.is_empty()
            && !tag.contains(['/', '%']);
        valid.then(|| tag.to_owned())
    }

    /// Status-only GET {download}/{owner}/{repo}/releases/download/{tag}/{asset} — true only on 2xx.
    pub(super) async fn asset_exists(&self, repo: &str, tag: &str, asset: &str) -> bool {
        let Some(url) = self.url(repo, &["releases", "download", tag, asset]) else { return false };
        matches!(self.client.get(url).send().await, Ok(response) if response.status().is_success())
    }
}
