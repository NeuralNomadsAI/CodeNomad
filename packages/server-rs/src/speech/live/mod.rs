//! Live voice WebSocket gateway (`/api/speech/conversation/live`),
//! matching `packages/server/src/speech/live-voice-gateway.ts`.
pub(crate) mod contract;
mod dictation;
pub(super) mod errors;
mod gemini;
mod news;
mod openai;
pub(super) mod protocol;
mod writer;

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Extension,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::Engine as _;
use futures_util::{StreamExt, future::OptionFuture};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::mpsc};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        Error as WsError, Message as WsMessage,
        client::IntoClientRequest,
        handshake::derive_accept_key,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};
use tokio_util::sync::CancellationToken;

use crate::{
    Shared,
    auth_types::{Channel, Principal},
    direct::voice_conversation,
};

use super::config::{
    VoiceConversationProvider, VoiceConversationProviderSettings, resolve_voice_conversation_provider,
};
use contract::{
    LIVE_VOICE_CLIENT_BYTES, LIVE_VOICE_ESTABLISH_MS, LIVE_VOICE_IDLE_MS, LIVE_VOICE_PROVIDER_BYTES,
    LIVE_VOICE_WORK_IDLE_MS, LiveVoiceClientMessage, LiveVoiceEndReason, LiveVoiceEngine, LiveVoiceScope,
    pcm_bytes_str, read_client_message, read_object,
};
use news::{News, NewsEvent, SessionWatcher};
use protocol::{ProtocolAction, VoiceProviderProtocol, voice_provider_connection};
use writer::{WriterCmd, WsWriter};

const MAX_SESSIONS: usize = 4;
/// Lets the application notice that a network change silently cut the call.
const PING_EVERY: Duration = Duration::from_secs(5);

/// A direct HTTPS connection remains owned by its listener through the WebSocket handoff.
#[derive(Clone, Default)]
pub(crate) struct VoiceUpgrade {
    pub(crate) finished: Arc<std::sync::OnceLock<CancellationToken>>,
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct TestOverrides {
    pub upstream_url: Option<String>,
    pub establish_ms: Option<u64>,
    pub idle_ms: Option<u64>,
    pub work_idle_ms: Option<u64>,
}

/// The running call of each user or device, cancelled when they start another.
type Calls = Arc<Mutex<HashMap<String, Arc<CancellationToken>>>>;

#[derive(Default)]
pub struct LiveVoiceGateway {
    calls: Calls,
    /// Held apart from `calls`, so that a dictation and a call never end each other.
    dictations: Calls,
    watcher: SessionWatcher,
    #[cfg(test)]
    test_overrides: Mutex<Option<TestOverrides>>,
}

impl LiveVoiceGateway {
    pub(crate) fn observe_event(&self, event: &Value) {
        self.watcher.observe_event(event);
    }

    pub(super) fn subscribe_sessions(&self) -> tokio::sync::broadcast::Receiver<news::SessionNotice> {
        self.watcher.subscribe()
    }

    pub(super) fn is_running(&self, session_id: &str) -> bool {
        self.watcher.is_running(session_id)
    }

    #[cfg(test)]
    pub(crate) fn set_test_overrides(&self, overrides: TestOverrides) {
        *self.test_overrides.lock().unwrap() = Some(overrides);
    }

    fn establish_duration(&self) -> Duration {
        #[cfg(test)]
        if let Some(ms) = self.test_overrides.lock().unwrap().as_ref().and_then(|o| o.establish_ms) {
            return Duration::from_millis(ms);
        }
        Duration::from_millis(LIVE_VOICE_ESTABLISH_MS)
    }

    fn idle_duration(&self) -> Duration {
        #[cfg(test)]
        if let Some(ms) = self.test_overrides.lock().unwrap().as_ref().and_then(|o| o.idle_ms) {
            return Duration::from_millis(ms);
        }
        Duration::from_millis(LIVE_VOICE_IDLE_MS)
    }

    fn work_idle_duration(&self) -> Duration {
        #[cfg(test)]
        if let Some(ms) = self.test_overrides.lock().unwrap().as_ref().and_then(|o| o.work_idle_ms) {
            return Duration::from_millis(ms);
        }
        Duration::from_millis(LIVE_VOICE_WORK_IDLE_MS)
    }

    fn upstream_url_override(&self) -> Option<String> {
        #[cfg(test)]
        if let Some(url) = self.test_overrides.lock().unwrap().as_ref().and_then(|o| o.upstream_url.clone()) {
            return Some(url);
        }
        None
    }
}

struct CallGuard {
    calls: Calls,
    identity: String,
    replaced: Arc<CancellationToken>,
}

impl CallGuard {
    /// Takes over from this user's previous call, which a network change may have left behind.
    fn acquire(calls: &Calls, identity: String) -> Option<Self> {
        let replaced = Arc::new(CancellationToken::new());
        let mut running = calls.lock().unwrap();
        if running.len() >= MAX_SESSIONS && !running.contains_key(&identity) {
            return None;
        }
        if let Some(previous) = running.insert(identity.clone(), replaced.clone()) {
            previous.cancel();
        }
        Some(Self { calls: calls.clone(), identity, replaced })
    }
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        let mut running = self.calls.lock().unwrap();
        if running.get(&self.identity).is_some_and(|call| Arc::ptr_eq(call, &self.replaced)) {
            running.remove(&self.identity);
        }
    }
}

struct Budget {
    capacity: f64,
    per_second: f64,
    tokens: f64,
    last: Instant,
}

impl Budget {
    fn new(capacity: f64, per_second: f64) -> Self {
        Self { capacity, per_second, tokens: capacity, last: Instant::now() }
    }

    fn consume(&mut self, cost: f64) -> bool {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.capacity);
        self.last = now;
        self.tokens -= cost;
        self.tokens >= 0.0
    }
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    trimmed.eq_ignore_ascii_case("localhost") || trimmed.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn is_preview_host(host: &str) -> bool {
    let host_only = host.split(':').next().unwrap_or(host).trim_end_matches('.');
    host_only.to_ascii_lowercase().ends_with(".preview.localhost")
}

/// `voiceSource`: validates `Origin` as an exact `https:` or loopback `http:` origin, never `.preview.localhost`.
pub(super) fn voice_source(origin: Option<&str>) -> Option<reqwest::Url> {
    let origin = origin?;
    let url = reqwest::Url::parse(origin).ok()?;
    if url.origin().ascii_serialization() != origin {
        return None;
    }
    let host = url.host_str()?;
    if host.trim_end_matches('.').to_ascii_lowercase().ends_with(".preview.localhost") {
        return None;
    }
    if url.scheme() == "https" || (url.scheme() == "http" && is_loopback_host(host)) { Some(url) } else { None }
}

fn refuse(status: Status) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONNECTION, HeaderValue::from_static("close"))
        .body(Body::empty())
        .unwrap_or_else(|_| status.into_response())
}

fn client_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(LIVE_VOICE_CLIENT_BYTES);
    cfg.max_frame_size = Some(LIVE_VOICE_CLIENT_BYTES);
    cfg
}

fn provider_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(LIVE_VOICE_PROVIDER_BYTES);
    cfg.max_frame_size = Some(LIVE_VOICE_PROVIDER_BYTES);
    cfg
}

fn has_upgrade_token(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade")))
}

pub(super) async fn upgrade(
    State(app): State<Shared>,
    channel: Option<Extension<Channel>>,
    mut request: Request,
) -> Response {
    if request.method() != Method::GET {
        return refuse(Status::NOT_FOUND);
    }
    if request.headers().contains_key(header::SEC_WEBSOCKET_PROTOCOL) {
        return refuse(Status::NOT_FOUND);
    }
    let query = request.uri().query();
    // `None` is a dictation.
    let engine = LiveVoiceEngine::from_query(query);
    if engine.is_none() && query != Some(dictation::QUERY) {
        return refuse(Status::NOT_FOUND);
    }
    let host = request.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if is_preview_host(host) {
        return refuse(Status::FORBIDDEN);
    }
    let origin = request.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok());
    let Some(parsed_origin) = voice_source(origin) else {
        return refuse(Status::FORBIDDEN);
    };
    if channel.is_none() && !is_loopback_host(parsed_origin.host_str().unwrap_or("")) {
        return refuse(Status::FORBIDDEN);
    }

    let Some(principal) = request.extensions().get::<Principal>().cloned() else {
        return refuse(Status::UNAUTHORIZED);
    };
    if principal.0.is_cancelled() {
        return refuse(Status::UNAUTHORIZED);
    }

    let (identity, device, socket_cancel) = if let Some(Extension(ch)) = channel {
        if ch.socket.is_cancelled() {
            return refuse(Status::UNAUTHORIZED);
        }
        let Some(device_id) = *ch.principal.lock().unwrap() else {
            return refuse(Status::UNAUTHORIZED);
        };
        // A paired server's relayed voice outlives the HTTP connection it upgraded: device
        // revocation (the principal) and the relay's own tunnel end it.
        let paired_server = request.headers().get("x-codenomad-server-request").is_some_and(|v| v == "1");
        (format!("remote-device:{device_id}"), Some(device_id.to_string()), (!paired_server).then_some(ch.socket))
    } else {
        let cookie_key =
            crate::auth_types::cookies(request.headers(), app.auth.cookie_name()).ok().and_then(|(k, _)| k);
        let user = cookie_key
            .as_deref()
            .and_then(|k| app.auth.cookie_user(k))
            .unwrap_or_else(|| app.auth.default_username().to_owned());
        (format!("direct:{user}"), None, None)
    };

    let upgrade_headers = request.headers().get_all(header::UPGRADE).iter().count();
    let version_headers = request.headers().get_all(header::SEC_WEBSOCKET_VERSION).iter().count();
    let key_headers = request.headers().get_all(header::SEC_WEBSOCKET_KEY).iter().count();
    if upgrade_headers != 1
        || version_headers != 1
        || key_headers != 1
        || !has_upgrade_token(request.headers())
        || !request.headers().get(header::UPGRADE).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        || !request.headers().get(header::SEC_WEBSOCKET_VERSION).is_some_and(|v| v.as_bytes() == b"13")
    {
        return refuse(Status::BAD_REQUEST);
    }
    let Some(ws_key) = request.headers().get(header::SEC_WEBSOCKET_KEY).and_then(|v| v.to_str().ok()) else {
        return refuse(Status::BAD_REQUEST);
    };
    let Ok(decoded_key) = base64::engine::general_purpose::STANDARD.decode(ws_key) else {
        return refuse(Status::BAD_REQUEST);
    };
    if decoded_key.len() != 16 {
        return refuse(Status::BAD_REQUEST);
    }
    let accept = derive_accept_key(ws_key.as_bytes());
    let Ok(accept_header) = HeaderValue::from_str(&accept) else {
        return refuse(Status::BAD_REQUEST);
    };

    let on_upgrade = hyper::upgrade::on(&mut request);
    let finished = request
        .extensions()
        .get::<VoiceUpgrade>()
        .map(|upgrade| upgrade.finished.get_or_init(CancellationToken::new).clone().drop_guard());
    let gateway_app = app.clone();
    tokio::spawn(async move {
        let _finished = finished;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let client =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(client_ws_config())).await;
        match engine {
            Some(engine) => {
                run_session(gateway_app, client, engine, (identity, device), principal, socket_cancel).await
            }
            None => dictation::run(gateway_app, client, identity, principal, socket_cancel).await,
        }
    });

    Response::builder()
        .status(Status::SWITCHING_PROTOCOLS)
        .header(header::UPGRADE, HeaderValue::from_static("websocket"))
        .header(header::CONNECTION, HeaderValue::from_static("Upgrade"))
        .header(header::SEC_WEBSOCKET_ACCEPT, accept_header)
        .body(Body::empty())
        .unwrap_or_else(|_| refuse(Status::INTERNAL_SERVER_ERROR))
}

type ClientWs = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;
type UpstreamWs = WebSocketStream<MaybeTlsStream<TcpStream>>;
type PendingConnect = Pin<Box<dyn Future<Output = Result<UpstreamWs, LiveVoiceEndReason>> + Send>>;

async fn close_client(client: &mut ClientWs, reason: LiveVoiceEndReason) {
    let frame = CloseFrame { code: CloseCode::from(reason.close_code()), reason: reason.as_str().into() };
    let _ = tokio::time::timeout(Duration::from_secs(1), client.close(Some(frame))).await;
}

fn secret_needles(api_key: &str) -> (String, String) {
    let encoded_key = serde_json::to_string(api_key)
        .ok()
        .and_then(|s| s.strip_prefix('"').and_then(|inner| inner.strip_suffix('"')).map(str::to_owned))
        .unwrap_or_else(|| api_key.to_owned());
    let mut serializer = reqwest::Url::parse("https://placeholder.invalid").unwrap();
    serializer.query_pairs_mut().append_pair("key", api_key);
    let uri_key = serializer.query().and_then(|q| q.strip_prefix("key=")).unwrap_or(api_key).to_owned();
    (encoded_key, uri_key)
}

fn send_client_json(
    client_writer: &WsWriter,
    value: &Value,
    encoded_key: &str,
    uri_key: &str,
) -> Result<(), LiveVoiceEndReason> {
    let message = serde_json::to_string(value).map_err(|_| LiveVoiceEndReason::ProviderError)?;
    if message.len() > LIVE_VOICE_PROVIDER_BYTES {
        return Err(LiveVoiceEndReason::Limit);
    }
    if (!encoded_key.is_empty() && message.contains(encoded_key)) || (!uri_key.is_empty() && message.contains(uri_key))
    {
        return Err(LiveVoiceEndReason::ProviderError);
    }
    client_writer.try_send_text(message)
}

fn send_upstream_json(upstream_writer: &Option<WsWriter>, value: &Value) -> Result<(), LiveVoiceEndReason> {
    let Some(writer) = upstream_writer.as_ref() else {
        return Err(LiveVoiceEndReason::Connection);
    };
    let message = serde_json::to_string(value).map_err(|_| LiveVoiceEndReason::ProviderError)?;
    if message.len() > LIVE_VOICE_CLIENT_BYTES + 1024 {
        return Err(LiveVoiceEndReason::Limit);
    }
    writer.try_send_text(message)
}

async fn connect_upstream(
    app: Shared,
    settings: VoiceConversationProviderSettings,
    establish: Duration,
) -> Result<UpstreamWs, LiveVoiceEndReason> {
    let conn = voice_provider_connection(&settings);
    let url = app.live_voice.upstream_url_override().unwrap_or(conn.url);
    let mut req = url.into_client_request().map_err(|_| LiveVoiceEndReason::ProviderError)?;
    for (name, value) in conn.headers {
        let header_name = axum::http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| LiveVoiceEndReason::ProviderError)?;
        let header_val = HeaderValue::from_str(&value).map_err(|_| LiveVoiceEndReason::ProviderError)?;
        req.headers_mut().insert(header_name, header_val);
    }
    let connected = tokio::time::timeout(establish, connect_async_with_config(req, Some(provider_ws_config()), false))
        .await
        .map_err(|_| LiveVoiceEndReason::SetupTimeout)?
        .map_err(|error| match error {
            // The provider answered and refused, so trying again would not help.
            WsError::Http(_) => LiveVoiceEndReason::ProviderError,
            _ => LiveVoiceEndReason::ProviderDisconnected,
        })?;
    Ok(connected.0)
}

async fn run_session(
    app: Shared,
    mut client: ClientWs,
    engine: LiveVoiceEngine,
    (identity, device): (String, Option<String>),
    principal: Principal,
    socket_cancel: Option<CancellationToken>,
) {
    let Some(settings) = resolve_voice_conversation_provider(&app.settings, engine.provider()) else {
        close_client(&mut client, LiveVoiceEndReason::Unconfigured).await;
        return;
    };
    if settings.provider != engine.provider() {
        close_client(&mut client, LiveVoiceEndReason::Unconfigured).await;
        return;
    }
    let Some(call) = CallGuard::acquire(&app.live_voice.calls, identity) else {
        close_client(&mut client, LiveVoiceEndReason::Busy).await;
        return;
    };

    let (encoded_key, uri_key) = secret_needles(&settings.api_key);
    let establish = app.live_voice.establish_duration();
    let idle_duration = app.live_voice.idle_duration();
    let work_idle_duration = app.live_voice.work_idle_duration();

    let setup_sleep = tokio::time::sleep(establish);
    tokio::pin!(setup_sleep);
    let mut setup_active = true;

    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);

    let idle_sleep = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(idle_sleep);
    let work_idle_sleep = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(work_idle_sleep);
    let mut idle_active = false;
    let mut waiting_for_agent = false;
    let mut waiting_sent = false;

    let mut client_messages = Budget::new(120.0, 120.0);
    let audio_bps = (engine.input_rate() * 2) as f64;
    let mut audio_rate = Budget::new(audio_bps, audio_bps * 1.1);
    let mut client_data = Budget::new((128 * 1024) as f64, (128 * 1024) as f64);
    let mut provider_messages = Budget::new(512.0, 256.0);
    let mut provider_data = Budget::new((1024 * 1024) as f64, (1024 * 1024) as f64);
    let mut client_control = Budget::new(20.0, 5.0);

    let (client_sink, mut client_stream) = client.split();
    let client_writer = WsWriter::spawn(client_sink);
    let client_write_failed = client_writer.failed.clone();

    let mut protocol: Option<VoiceProviderProtocol> = None;
    let mut pending_connect: Option<PendingConnect> = None;
    let mut upstream_stream: Option<futures_util::stream::SplitStream<UpstreamWs>> = None;
    let mut upstream_writer: Option<WsWriter> = None;
    let mut upstream_write_failed = CancellationToken::new();
    let mut actions = Vec::new();
    let (tool_done, mut tool_results) = mpsc::unbounded_channel::<(String, String)>();
    let mut news = News::none();
    // The conversation on the user's screen, when a Direct call's application tells it.
    let mut open: Option<Option<String>> = None;
    // What the model is told about it, being read; a newer change drops the older read.
    let mut context_read: Option<voice_conversation::ScreenContext> = None;
    let shutdown = app.events.shutdown.clone();

    let (end_reason, hard): (LiveVoiceEndReason, bool) = 'session: loop {
        let next_upstream = async {
            match upstream_stream.as_mut() {
                Some(ws) => ws.next().await,
                None => std::future::pending().await,
            }
        };
        let next_connect = async {
            match pending_connect.as_mut() {
                Some(fut) => fut.await,
                None => std::future::pending().await,
            }
        };

        let next_socket_cancel = async {
            match socket_cancel.as_ref() {
                Some(tok) => tok.cancelled().await,
                None => std::future::pending().await,
            }
        };

        let event_result: Result<(), (LiveVoiceEndReason, bool)> = tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err((LiveVoiceEndReason::Revoked, false)),
            _ = next_socket_cancel => Err((LiveVoiceEndReason::Revoked, false)),
            _ = shutdown.cancelled() => Err((LiveVoiceEndReason::Stopped, false)),
            _ = client_write_failed.cancelled() => Err((LiveVoiceEndReason::Connection, true)),
            _ = upstream_write_failed.cancelled() => Err((LiveVoiceEndReason::Connection, true)),
            _ = &mut setup_sleep, if setup_active => Err((LiveVoiceEndReason::SetupTimeout, false)),
            _ = call.replaced.cancelled() => Err((LiveVoiceEndReason::Busy, false)),
            _ = &mut idle_sleep, if idle_active && !waiting_for_agent => Err((LiveVoiceEndReason::Idle, false)),
            _ = &mut work_idle_sleep, if idle_active => Err((LiveVoiceEndReason::Idle, false)),
            _ = ping.tick() => {
                let _ = client_writer.tx.try_send(WriterCmd::Ping);
                Ok(())
            }
            connected = next_connect => {
                pending_connect = None;
                match connected {
                    Ok(ws) => {
                        let (sink, stream) = ws.split();
                        let writer = WsWriter::spawn(sink);
                        upstream_write_failed = writer.failed.clone();
                        upstream_writer = Some(writer);
                        upstream_stream = Some(stream);
                        if let Some(proto) = protocol.as_mut() {
                            actions.clear();
                            proto.opened(&mut actions);
                        }
                        Ok(())
                    }
                    Err(reason) => Err((reason, false)),
                }
            }
            Some((id, output)) = tool_results.recv() => {
                if let Some(proto) = protocol.as_mut() {
                    actions.clear();
                    proto.client(LiveVoiceClientMessage::ToolResult { id, output }, &mut actions);
                }
                Ok(())
            }
            Some(text) = OptionFuture::from(context_read.as_mut()) => {
                context_read = None;
                if let Some(proto) = protocol.as_mut() {
                    actions.clear();
                    proto.context(text, &mut actions);
                }
                Ok(())
            }
            event = news.due(&app, protocol.as_ref().and_then(VoiceProviderProtocol::pause)) => {
                if event == NewsEvent::Announce
                    && let Some(text) = news.take(&app).await
                    && let Some(proto) = protocol.as_mut()
                {
                    actions.clear();
                    proto.announce(&text, &mut actions);
                }
                Ok(())
            }
            msg = client_stream.next() => {
                match msg {
                    None => Err((LiveVoiceEndReason::Stopped, false)),
                    Some(Err(_)) => Err((LiveVoiceEndReason::InvalidMessage, true)),
                    Some(Ok(WsMessage::Close(_))) => Err((LiveVoiceEndReason::Stopped, false)),
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {
                        // tungstenite answers pings automatically; only enforce the control frame budget.
                        if !client_control.consume(1.0) { Err((LiveVoiceEndReason::Limit, true)) } else { Ok(()) }
                    }
                    Some(Ok(WsMessage::Frame(_))) => Ok(()),
                    Some(Ok(WsMessage::Binary(_))) => Err((LiveVoiceEndReason::InvalidMessage, false)),
                    Some(Ok(WsMessage::Text(text))) => {
                        let bytes = text.as_bytes();
                        if !client_messages.consume(1.0) || !client_data.consume(bytes.len() as f64) {
                            Err((LiveVoiceEndReason::Limit, false))
                        } else {
                            let parsed = read_object(bytes).and_then(|obj| read_client_message(&obj));
                            match parsed {
                                None => Err((LiveVoiceEndReason::InvalidMessage, false)),
                                Some(LiveVoiceClientMessage::Stop) => Err((LiveVoiceEndReason::Stopped, false)),
                                Some(LiveVoiceClientMessage::Start { scope, history, memory }) => {
                                    if protocol.is_some() {
                                        Err((LiveVoiceEndReason::InvalidMessage, false))
                                    } else {
                                        match &scope {
                                            LiveVoiceScope::Direct(conversation) => {
                                                open.clone_from(conversation);
                                                context_read = open
                                                    .clone()
                                                    .map(|open| voice_conversation::context(&app, open));
                                                news = News::follow_direct(&app, conversation, history.is_some());
                                            }
                                            LiveVoiceScope::Session(ctx) => {
                                                news = News::follow_session(
                                                    &app,
                                                    ctx.session_id.clone(),
                                                    ctx.status == "running",
                                                );
                                            }
                                        }
                                        let mut started = VoiceProviderProtocol::new(&settings, &scope);
                                        if let Some(memory) = memory {
                                            started.recall(&memory);
                                        }
                                        if let Some(history) = history {
                                            started.resume(&history);
                                        }
                                        protocol = Some(started);
                                        pending_connect = Some(Box::pin(connect_upstream(
                                            app.clone(),
                                            settings.clone(),
                                            establish,
                                        )));
                                        Ok(())
                                    }
                                }
                                Some(LiveVoiceClientMessage::Conversation { session }) => match open.as_mut() {
                                    Some(open) => {
                                        open.clone_from(&session);
                                        news.set_open_session(&app, session.clone());
                                        context_read = Some(voice_conversation::context(&app, session));
                                        Ok(())
                                    }
                                    None => Err((LiveVoiceEndReason::InvalidMessage, false)),
                                },
                                Some(other) => {
                                    if let Some(proto) = protocol.as_mut() {
                                        if let LiveVoiceClientMessage::Audio { ref pcm } = other
                                            && !audio_rate.consume(pcm_bytes_str(pcm) as f64)
                                        {
                                            Err((LiveVoiceEndReason::Limit, false))
                                        } else {
                                            if let LiveVoiceClientMessage::ToolResult { ref id, .. } = other
                                                && matches!(
                                                    proto.pending_tool_name(id),
                                                    Some("get_session_status" | "get_last_reply" | "get_recent_errors")
                                                )
                                                && let Some(sid) = news.session_id().map(str::to_owned)
                                            {
                                                news.told_session_read(&sid);
                                            }
                                            actions.clear();
                                            proto.client(other, &mut actions);
                                            Ok(())
                                        }
                                    } else {
                                        Err((LiveVoiceEndReason::InvalidMessage, false))
                                    }
                                }
                            }
                        }
                    }
                }
            }
            msg = next_upstream => {
                match msg {
                    None => Err((LiveVoiceEndReason::ProviderDisconnected, false)),
                    Some(Err(_)) => Err((LiveVoiceEndReason::ProviderDisconnected, false)),
                    Some(Ok(WsMessage::Close(frame))) => {
                        let reason = if settings.provider == VoiceConversationProvider::GeminiLive {
                            errors::classify_gemini_close(frame.as_ref())
                        } else {
                            LiveVoiceEndReason::ProviderDisconnected
                        };
                        Err((reason, false))
                    }
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_))) => Ok(()),
                    Some(Ok(WsMessage::Text(text))) => {
                        let bytes = text.as_bytes();
                        if !provider_messages.consume(1.0) || !provider_data.consume(bytes.len() as f64) {
                            Err((LiveVoiceEndReason::Limit, false))
                        } else if let Some(obj) = read_object(bytes) {
                            if let Some(proto) = protocol.as_mut() {
                                actions.clear();
                                proto.receive(&obj, &mut actions);
                            }
                            Ok(())
                        } else {
                            Err((LiveVoiceEndReason::ProviderError, false))
                        }
                    }
                    Some(Ok(WsMessage::Binary(bin))) => {
                        if settings.provider != VoiceConversationProvider::GeminiLive {
                            Err((LiveVoiceEndReason::ProviderError, false))
                        } else if !provider_messages.consume(1.0) || !provider_data.consume(bin.len() as f64) {
                            Err((LiveVoiceEndReason::Limit, false))
                        } else if let Some(obj) = read_object(&bin) {
                            if let Some(proto) = protocol.as_mut() {
                                actions.clear();
                                proto.receive(&obj, &mut actions);
                            }
                            Ok(())
                        } else {
                            Err((LiveVoiceEndReason::ProviderError, false))
                        }
                    }
                }
            }
        };

        if let Err(exit) = event_result {
            break 'session exit;
        }

        for action in actions.drain(..) {
            match action {
                ProtocolAction::SendUpstream(val) => {
                    if let Err(reason) = send_upstream_json(&upstream_writer, &val) {
                        break 'session (reason, false);
                    }
                }
                ProtocolAction::EmitClient(val) => {
                    news.sent(&val);
                    if val.get("type").and_then(Value::as_str) == Some("ready") {
                        setup_active = false;
                        let now = tokio::time::Instant::now();
                        idle_sleep.as_mut().reset(now + idle_duration);
                        work_idle_sleep.as_mut().reset(now + work_idle_duration);
                        idle_active = true;
                    }
                    if let Err(reason) = send_client_json(&client_writer, &val, &encoded_key, &uri_key) {
                        break 'session (reason, false);
                    }
                }
                ProtocolAction::RunTool { id, tool } => {
                    news.told(&app, &tool, open.as_ref().and_then(Option::as_deref));
                    let (app, principal, device) = (app.clone(), principal.clone(), device.clone());
                    let (done, open) = (tool_done.clone(), open.clone().flatten());
                    tokio::spawn(async move {
                        let output = crate::direct::voice::run(&app, &principal, device, open, tool).await;
                        let _ = done.send((id, output));
                    });
                }
                ProtocolAction::SpeechActivity { human } => {
                    news.heard();
                    let now = tokio::time::Instant::now();
                    idle_sleep.as_mut().reset(now + idle_duration);
                    if human {
                        work_idle_sleep.as_mut().reset(now + work_idle_duration);
                        let activity = json!({ "type": "activity" });
                        if let Err(reason) = send_client_json(&client_writer, &activity, &encoded_key, &uri_key) {
                            break 'session (reason, false);
                        }
                    }
                }
                ProtocolAction::Stop(reason) => {
                    break 'session (reason, false);
                }
            }
        }
        let now_waiting = news.has_working_agent();
        if waiting_for_agent && !now_waiting && idle_active {
            idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_duration);
        }
        waiting_for_agent = now_waiting;
        if idle_active && waiting_sent != waiting_for_agent {
            let msg = json!({ "type": "waiting", "active": waiting_for_agent });
            if let Err(reason) = send_client_json(&client_writer, &msg, &encoded_key, &uri_key) {
                break 'session (reason, false);
            }
            waiting_sent = waiting_for_agent;
        }
    };

    drop(pending_connect);
    drop(upstream_stream);
    if let Some(writer) = upstream_writer {
        writer.abort();
    }
    drop(client_stream);
    client_writer.close_or_abort(end_reason, hard).await;
}
