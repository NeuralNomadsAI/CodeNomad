use std::{
    error::Error as _,
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use reqwest::{Client, Response, StatusCode as Status, Url};
use tokio::time::{Instant, timeout_at};

use super::Endpoint;

const FIRST_ATTEMPT: Duration = Duration::from_secs(10);
const READ_BUDGET: Duration = Duration::from_secs(20);

pub(crate) trait HttpClient: Sync {
    fn http_client(&self) -> &Client;
}

impl HttpClient for Client {
    fn http_client(&self) -> &Client {
        self
    }
}

/// One deadline and one retry allowance for the fresh GETs that prove an action's ownership.
pub(crate) struct ProofReadBudget {
    pub(crate) deadline: Instant,
    first_attempt: Option<Duration>,
    retry_available: Arc<AtomicBool>,
}

impl ProofReadBudget {
    pub(crate) fn new() -> Self {
        Self::ending_at(Instant::now() + READ_BUDGET)
    }

    pub(crate) fn ending_at(deadline: Instant) -> Self {
        Self { deadline, first_attempt: Some(FIRST_ATTEMPT), retry_available: Arc::new(AtomicBool::new(true)) }
    }

    pub(crate) fn single(timeout: Duration) -> Self {
        Self {
            deadline: Instant::now() + timeout,
            first_attempt: None,
            retry_available: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn capped(&self, deadline: Instant) -> Self {
        Self {
            deadline: deadline.min(self.deadline),
            first_attempt: self.first_attempt,
            retry_available: self.retry_available.clone(),
        }
    }

    pub(crate) async fn get<T, F: Future<Output = Result<T, ReadFailure>>>(
        &self,
        client: &impl HttpClient,
        endpoint: &Endpoint,
        url: Url,
        consume: impl Fn(Response) -> F,
    ) -> Result<T, ReadFailure> {
        let http = client.http_client();
        let start = Instant::now();
        let deadline =
            if self.first_attempt.is_some() { self.deadline.min(start + READ_BUDGET) } else { self.deadline };
        if start >= deadline {
            return Err(ReadFailure::BudgetSpent);
        }
        let first = self
            .first_attempt
            .filter(|_| self.retry_available.load(Relaxed))
            .map_or(deadline, |limit| deadline.min(start + limit));
        let attempted = AtomicBool::new(false);
        let attempt = || async {
            if Instant::now() >= deadline {
                return Err(if attempted.load(Relaxed) { ReadFailure::Timeout } else { ReadFailure::BudgetSpent });
            }
            attempted.store(true, Relaxed);
            let response = http.get(url.clone()).basic_auth("opencode", Some(&endpoint.password)).send().await?;
            if matches!(response.status(), Status::BAD_GATEWAY | Status::SERVICE_UNAVAILABLE) {
                response.error_for_status_ref()?;
            }
            consume(response).await
        };
        {
            let claim_retry = || Instant::now() < deadline && self.retry_available.swap(false, Relaxed);
            let in_flight = attempt();
            tokio::pin!(in_flight);
            match timeout_at(first, &mut in_flight).await {
                Ok(result) if !result.as_ref().is_err_and(ReadFailure::transient) || !claim_retry() => return result,
                Ok(_) => {}
                Err(_) if Instant::now() >= deadline => return Err(ReadFailure::Timeout),
                Err(_) if !claim_retry() => {
                    // Another read used the retry. Keep this request alive until the hard deadline.
                    return timeout_at(deadline, in_flight).await.unwrap_or(Err(ReadFailure::Timeout));
                }
                Err(_) => {}
            }
        }
        timeout_at(deadline, attempt()).await.unwrap_or(Err(ReadFailure::Timeout))
    }
}

#[derive(Debug)]
pub(crate) enum ReadFailure {
    BudgetSpent,
    Timeout,
    Transport(reqwest::Error),
    Invalid,
}

impl From<reqwest::Error> for ReadFailure {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error)
    }
}

impl ReadFailure {
    fn transient(&self) -> bool {
        let error = match self {
            Self::BudgetSpent => return false,
            Self::Timeout => return true,
            Self::Transport(error) => error,
            Self::Invalid => return false,
        };
        if error.is_timeout() || matches!(error.status(), Some(Status::BAD_GATEWAY | Status::SERVICE_UNAVAILABLE)) {
            return true;
        }
        let mut cause = error.source();
        while let Some(error) = cause {
            if error.downcast_ref::<io::Error>().is_some_and(|err| err.kind() == io::ErrorKind::ConnectionReset) {
                return true;
            }
            cause = error.source();
        }
        false
    }
}

pub(crate) async fn read_bytes(mut response: Response, max: usize) -> Result<Vec<u8>, ReadFailure> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let need = body.len().checked_add(chunk.len()).filter(|&need| need <= max).ok_or(ReadFailure::Invalid)?;
        if need > body.capacity() {
            let target = (body.capacity().max(8192).saturating_mul(2)).max(need).min(max);
            body.reserve_exact(target - body.len());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(crate) async fn read_json(response: Response, max: usize) -> Result<serde_json::Value, ReadFailure> {
    let bytes = read_bytes(response, max).await?;
    if bytes.len() > 32 * 1024 {
        tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes)).await.map_err(|_| ReadFailure::Invalid)?
    } else {
        serde_json::from_slice(&bytes)
    }
    .map_err(|_| ReadFailure::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use std::sync::{Arc, atomic::AtomicUsize};

    async fn serve(routes: Router) -> (Client, Endpoint, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let endpoint = Endpoint { url, password: "synthetic".into(), version: String::new(), pid: 0 };
        (client, endpoint, tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() }))
    }

    async fn checked(response: Response) -> Result<(), ReadFailure> {
        response.error_for_status()?;
        Ok(())
    }

    #[tokio::test]
    async fn transient_status_uses_one_retry_across_the_action() {
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let (client, endpoint, server) = serve(Router::new().route(
            "/",
            get(move || {
                let hit = count.fetch_add(1, Relaxed);
                async move { if hit == 1 { Status::OK } else { Status::SERVICE_UNAVAILABLE } }
            }),
        ))
        .await;
        let budget = ProofReadBudget::new();
        budget.get(&client, &endpoint, endpoint.url.clone(), checked).await.unwrap();
        assert!(budget.get(&client, &endpoint, endpoint.url.clone(), checked).await.is_err());
        assert_eq!(hits.load(Relaxed), 3);
        server.abort();
    }

    #[tokio::test]
    async fn a_timed_out_get_retries_inside_the_original_deadline() {
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let (client, endpoint, server) = serve(Router::new().route(
            "/",
            get(move || {
                count.fetch_add(1, Relaxed);
                std::future::pending::<Status>()
            }),
        ))
        .await;
        let mut budget = ProofReadBudget::ending_at(Instant::now() + Duration::from_millis(600));
        budget.first_attempt = Some(Duration::from_millis(300));
        let read = budget.get(&client, &endpoint, endpoint.url.clone(), checked);
        let result = timeout_at(budget.deadline + Duration::from_millis(150), read).await.unwrap();
        assert!(matches!(result, Err(ReadFailure::Timeout)));
        assert_eq!(hits.load(Relaxed), 2);
        assert!(budget.get(&client, &endpoint, endpoint.url.clone(), checked).await.is_err());
        assert_eq!(hits.load(Relaxed), 2, "a later proof must not dispatch after the deadline");
        server.abort();
    }

    #[tokio::test]
    async fn a_concurrent_get_keeps_its_first_attempt_when_another_get_retries() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let retries = Arc::new(AtomicUsize::new(0));
        let routes = Router::new()
            .route(
                "/slow",
                get({
                    let (entered, release) = (entered.clone(), release.clone());
                    move || {
                        let (entered, release) = (entered.clone(), release.clone());
                        async move {
                            entered.notify_one();
                            release.notified().await;
                            Status::OK
                        }
                    }
                }),
            )
            .route(
                "/retry",
                get({
                    let retries = retries.clone();
                    move || {
                        let first = retries.fetch_add(1, Relaxed) == 0;
                        async move { if first { Status::SERVICE_UNAVAILABLE } else { Status::OK } }
                    }
                }),
            );
        let (client, endpoint, server) = serve(routes).await;
        let budget = ProofReadBudget::new();
        let slow = budget.get(&client, &endpoint, endpoint.url.join("slow").unwrap(), checked);
        tokio::pin!(slow);
        tokio::select! {
            ready = tokio::time::timeout(Duration::from_secs(2), entered.notified()) => ready.unwrap(),
            _ = &mut slow => panic!("slow GET completed before its response was released"),
        }
        budget.get(&client, &endpoint, endpoint.url.join("retry").unwrap(), checked).await.unwrap();
        assert_eq!(retries.load(Relaxed), 2);

        tokio::time::pause();
        tokio::time::advance(FIRST_ATTEMPT + Duration::from_secs(1)).await;
        assert!(futures_util::poll!(&mut slow).is_pending());
        tokio::time::resume();
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), slow).await.unwrap().unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn dropping_the_read_cancels_the_in_flight_get() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let exited = tokio_util::sync::CancellationToken::new();
        let (client, endpoint, server) = serve(Router::new().route(
            "/",
            get({
                let entered = entered.clone();
                let exited = exited.clone();
                move || {
                    let entered = entered.clone();
                    let guard = exited.clone().drop_guard();
                    async move {
                        let _guard = guard;
                        entered.notify_one();
                        std::future::pending::<Status>().await
                    }
                }
            }),
        ))
        .await;
        let budget = ProofReadBudget::new();
        let mut read = Box::pin(budget.get(&client, &endpoint, endpoint.url.clone(), checked));
        tokio::select! {
            _ = entered.notified() => {}
            _ = &mut read => panic!("read completed while upstream was stalled"),
        }
        drop(read);
        tokio::time::timeout(Duration::from_secs(2), exited.cancelled()).await.unwrap();
        server.abort();
    }
}
