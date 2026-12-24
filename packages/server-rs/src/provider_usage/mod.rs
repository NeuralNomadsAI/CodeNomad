//! Conversation Status provider usage: owned native session, projected credentials and bounded quota reads.
mod accounts;
mod codex;
mod google;
mod owned;
mod plans;
mod plugin;
mod quota_marks;
pub(crate) mod quota_recovery;
#[cfg(test)]
mod quota_recovery_tests;
pub(crate) mod quota_wait;
mod read;
pub(crate) mod selection;
#[cfg(test)]
mod selection_tests;
mod shared;
mod special;
mod subscriptions;
mod turn_recovery;
mod windows;
mod xai;

#[cfg(test)]
use std::time::Duration;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use axum::{
    Router,
    routing::{delete, get},
};
use tokio::sync::Mutex as AsyncMutex;

use self::owned::{Owned, Refusal};
pub(super) use self::read::read_snapshot_for_session;
use self::shared::{Http, Quota};
#[cfg(test)]
use self::windows::include_model_windows;
use self::windows::{model_key, model_rank, model_window_key, selected_model};
use crate::{Shared, opencode_wire::Endpoint, shared::now_ms};

#[derive(Default)]
pub struct State {
    http: OnceLock<Http>,
    cache: Mutex<VecDeque<Cached>>,
    flights: Mutex<HashMap<String, Weak<Flight>>>,
    codex: Mutex<VecDeque<Cached>>,
    google: Mutex<VecDeque<google::Token>>,
    claude: Mutex<VecDeque<subscriptions::ClaudeRead>>,
    pub(crate) accounts: selection::AccountService,
    pub(crate) waits: quota_wait::Waits,
}

#[derive(Default)]
struct Flight {
    lock: AsyncMutex<()>,
    codex: Mutex<CodexSelection>,
}

#[derive(Default)]
struct CodexSelection {
    generation: u64,
    identity: Option<String>,
}
impl State {
    #[cfg(test)]
    pub(crate) fn with_test_accounts(fixture: reqwest::Url, settle: Duration) -> Self {
        Self::with_test_accounts_timeout(fixture, settle, Duration::from_secs(15))
    }
    #[cfg(test)]
    pub(crate) fn with_test_accounts_timeout(
        fixture: reqwest::Url,
        settle: Duration,
        preflight_timeout: Duration,
    ) -> Self {
        let http = OnceLock::new();
        let _ = http.set(Http::with_fixture(fixture).expect("Test fixture client unavailable"));
        Self {
            http,
            cache: Default::default(),
            flights: Default::default(),
            codex: Default::default(),
            google: Default::default(),
            claude: Default::default(),
            accounts: selection::AccountService::with_timeouts(settle, preflight_timeout),
            waits: Default::default(),
        }
    }
    pub(super) fn http(&self) -> &Http {
        self.http.get_or_init(|| Http::open().expect("Provider usage client unavailable"))
    }
    fn flight(&self, identity: &str) -> Arc<Flight> {
        let mut flights = self.flights.lock().unwrap();
        if let Some(flight) = flights.get(identity).and_then(Weak::upgrade) {
            return flight;
        }
        flights.retain(|_, task| task.strong_count() > 0);
        let flight = Arc::new(Flight::default());
        flights.insert(identity.into(), Arc::downgrade(&flight));
        flight
    }
}
#[derive(Default)]
struct Context {
    integration: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    status: &'static str,
}
struct Cached {
    slot: String,
    identity: String,
    expires: u64,
    stamp: u64,
    reading: Quota,
}
fn save(cache: &mut VecDeque<Cached>, value: Cached, limit: usize) {
    cache.retain(|c| c.slot != value.slot);
    if cache.len() >= limit {
        cache.pop_front();
    }
    cache.push_back(value);
}
fn load(cache: &Mutex<VecDeque<Cached>>, slot: &str, identity: &str) -> Option<(Quota, u64)> {
    cache
        .lock()
        .unwrap()
        .iter()
        .find(|e| e.slot == slot && e.identity == identity && e.expires > now_ms())
        .map(|e| (e.reading.clone(), e.stamp))
}
struct Provider {
    id: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
}
const PROVIDERS: &[Provider] = &[
    Provider { id: "codex", name: "Codex", aliases: &["openai", "codex", "chatgpt"] },
    Provider { id: "github-copilot", name: "GitHub Copilot", aliases: &["github-copilot", "copilot"] },
    Provider {
        id: "kimi-for-coding",
        name: "Kimi for Coding",
        aliases: &["kimi-for-coding", "kimi", "kimi-code-plan-cn", "kimi-code-plan-global"],
    },
    Provider { id: "nano-gpt", name: "NanoGPT", aliases: &["nano-gpt", "nanogpt", "nano_gpt"] },
    Provider { id: "openrouter", name: "OpenRouter", aliases: &["openrouter"] },
    Provider { id: "zai-coding-plan", name: "z.ai", aliases: &["zai-coding-plan", "zai", "z.ai"] },
    Provider {
        id: "zhipuai-coding-plan",
        name: "Zhipu AI Coding Plan",
        aliases: &["zhipuai-coding-plan", "zhipuai", "zhipu"],
    },
    Provider { id: "wafer", name: "Wafer.ai", aliases: &["wafer", "wafer-ai", "wafer_ai", "wafer.ai"] },
    Provider { id: "minimax-coding-plan", name: "MiniMax Coding Plan", aliases: &["minimax-coding-plan", "minimax"] },
    Provider {
        id: "minimax-cn-coding-plan",
        name: "MiniMax Coding Plan CN",
        aliases: &["minimax-cn-coding-plan", "minimaxi"],
    },
    Provider { id: "cursor", name: "Cursor", aliases: &["cursor"] },
    Provider { id: "ollama-cloud", name: "Ollama Cloud", aliases: &["ollama-cloud", "ollamacloud"] },
    Provider { id: "opencode-go", name: "OpenCode Go", aliases: &["opencode-go", "opencode"] },
    Provider { id: "xai", name: "xAI", aliases: &["xai", "grok"] },
    Provider { id: "command-code", name: "Command Code", aliases: &["command-code"] },
    Provider { id: "deepseek", name: "DeepSeek", aliases: &["deepseek"] },
    Provider { id: "neuralwatt", name: "NeuralWatt", aliases: &["neuralwatt"] },
    Provider { id: "claude", name: "Claude", aliases: &["claude", "anthropic"] },
    Provider { id: "claude-code", name: "Claude", aliases: &["claude-code", "claude-agent"] },
    Provider { id: "cline-pass", name: "ClinePass", aliases: &["cline-pass"] },
    Provider { id: "deepinfra", name: "DeepInfra", aliases: &["deepinfra", "deep-infra", "deep_infra"] },
    Provider { id: "hyper", name: "Charm Hyper", aliases: &["hyper"] },
    Provider { id: "kilo", name: "Kilo Code", aliases: &["kilo", "kilocode", "kilo-code"] },
    Provider { id: "zenmux", name: "ZenMux", aliases: &["zenmux"] },
    Provider { id: "exe-dev", name: "exe.dev", aliases: &["exe-dev"] },
    Provider { id: "google", name: "Gemini CLI", aliases: &["google"] },
    Provider { id: "opencode-console", name: "OpenCode Console", aliases: &["opencode", "opencode-console"] },
];
const FREE: Provider = Provider { id: "opencode-free", name: "OpenCode Console", aliases: &["opencode"] };

fn resolve(id: &str) -> Option<&'static Provider> {
    PROVIDERS
        .iter()
        .rev()
        .find(|p| p.id.eq_ignore_ascii_case(id) || p.aliases.iter().any(|a| a.eq_ignore_ascii_case(id)))
}
pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/usage/{provider}", get(read::route))
        .route("/api/quota-waits/{session}", delete(quota_wait::cancel))
        .route(
            "/api/workspaces/{id}/provider-accounts/{integration}",
            get(accounts::get_route).put(accounts::put_route),
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        owned::{project, query},
        resolve,
        shared::{FIVE_HOURS, Fields, Usage, WEEK, arr, window},
        windows::public,
    };
    #[test]
    fn projection_uses_only_active_credentials_and_keeps_console_oauth() {
        let entries = json!([
            {"active":false,"integrationID":"xai","value":{"type":"key","key":"inactive"}},
            {"active":true,"integrationID":"opencode","value":{"type":"oauth","access":"synthetic","metadata":{"server":false}}},
            {"active":true,"integrationID":"opencode","value":{"type":"key","key":"unused"}},
            {"active":true,"integrationID":"github-copilot","value":{"type":"oauth","access":"synthetic","metadata":{"enterpriseUrl":"example.test"}}}
        ]);
        let auth = project(arr(&entries));
        assert!(auth.get("xai").is_none());
        assert_eq!(auth["opencode"]["type"], "oauth");
        assert_eq!(auth["opencode"]["server"], false);
        assert_eq!(auth["github-copilot"]["enterpriseUrl"], "example.test");
        assert_eq!(resolve("opencode").unwrap().id, "opencode-console");
        assert!(query(Some("instanceId=w&sessionId=s&modelId=&modelId=x")).is_none());
    }

    #[test]
    fn public_does_not_match_empty_model_key_in_fallback_lookup() {
        let mut usage = Usage::default();
        usage.windows.insert("5h".into(), window(Some(20.0), Some(FIVE_HOURS), None, None));
        usage.models.push((
            "Claude Sonnet".into(),
            Fields::from_iter([("7d".into(), window(Some(75.0), Some(WEEK), None, None))]),
        ));
        let body = public("claude", Some("---"), resolve("claude"), "Claude", Ok(usage), 1000);
        assert!(body["windows"].get("7d:Claude Sonnet").is_none());

        // Empty-key entry before a valid entry is skipped in favor of the matching entry.
        let mut empty_before_valid = Usage::default();
        empty_before_valid.windows.insert("5h".into(), window(Some(20.0), Some(FIVE_HOURS), None, None));
        empty_before_valid
            .models
            .push(("---".into(), Fields::from_iter([("7d".into(), window(Some(90.0), Some(WEEK), None, None))])));
        empty_before_valid.models.push((
            "Claude Sonnet".into(),
            Fields::from_iter([("7d".into(), window(Some(42.0), Some(WEEK), None, None))]),
        ));
        let body = public("claude", Some("claude-sonnet-4"), resolve("claude"), "Claude", Ok(empty_before_valid), 1000);
        assert!(body["windows"].get("7d:---").is_none());
        assert_eq!(body["windows"]["7d:Claude Sonnet"]["usedPercent"].as_f64(), Some(42.0));

        // Two different punctuation-only strings never match each other.
        let mut punctuation_entry = Usage::default();
        punctuation_entry.windows.insert("5h".into(), window(Some(20.0), Some(FIVE_HOURS), None, None));
        punctuation_entry
            .models
            .push(("---".into(), Fields::from_iter([("7d".into(), window(Some(90.0), Some(WEEK), None, None))])));
        let body = public("claude", Some("..."), resolve("claude"), "Claude", Ok(punctuation_entry), 1000);
        assert!(body["windows"].get("7d:---").is_none());
    }
}
