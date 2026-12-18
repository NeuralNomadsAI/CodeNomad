//! Bounded HTTP contracts for native OpenCode agents (`GET /api/agent`, `GET /api/agent/:id`,
//! `POST /api/session/:id/agent`) and pure selection helpers mirroring `packages/ui/src/types/session.ts`.
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::{Value, json};

const AGENT_CATALOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_AGENTS: usize = 512;
const BUILTIN_FALLBACKS: &[&str] = &["build", "plan"];

#[cfg(not(target_arch = "wasm32"))]
const AGENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentModel {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mode: String,
    pub hidden: bool,
    pub model: Option<AgentModel>,
}

/// Matches OpenCode TUI / Solid primary-agent visibility rule (`isSelectablePrimaryAgent`).
pub fn is_selectable_primary_agent(agent: &Agent) -> bool {
    !agent.hidden && agent.mode != "subagent"
}

/// Matches Solid `getSelectableAgentsForSession`.
pub fn selectable_agents<'a>(
    agents: &'a [Agent],
    current_agent_id: &str,
    is_child_session: bool,
) -> Vec<&'a Agent> {
    if !is_child_session {
        return agents
            .iter()
            .filter(|a| is_selectable_primary_agent(a))
            .collect();
    }
    let mut visible: Vec<&Agent> = agents.iter().filter(|a| !a.hidden).collect();
    if let Some(current_hidden) = agents.iter().find(|a| a.hidden && a.id == current_agent_id)
        && !visible.iter().any(|a| a.id == current_hidden.id)
    {
        visible.push(current_hidden);
    }
    visible
}

/// Matches Solid `resolveAgentId`.
pub fn resolve_agent_id(agents: &[Agent], value: &str) -> String {
    if let Some(exact) = agents.iter().find(|a| a.id == value) {
        return exact.id.clone();
    }
    let mut matches = agents.iter().filter(|a| a.name == value);
    match (matches.next(), matches.next()) {
        (Some(only), None) => only.id.clone(),
        _ => value.to_owned(),
    }
}

fn valid_agent_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.contains('/') && !id.chars().any(char::is_control)
}

fn parse_agent(row: &Value) -> Option<Agent> {
    let id = row["id"].as_str()?.trim();
    if !valid_agent_id(id) {
        return None;
    }
    let name = row["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(id);
    let description = row["description"].as_str().unwrap_or("").to_owned();
    let mode = row["mode"].as_str().unwrap_or("primary").to_owned();
    let hidden = row["hidden"].as_bool().unwrap_or(false);
    let model = row["model"]["id"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|model_id| AgentModel {
            provider_id: row["model"]["providerID"].as_str().unwrap_or("").to_owned(),
            model_id: model_id.to_owned(),
        });
    Some(Agent {
        id: id.to_owned(),
        name: name.to_owned(),
        description,
        mode,
        hidden,
        model,
    })
}

fn with_timeout(request: crate::http::RequestBuilder) -> crate::http::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        request.timeout(AGENT_TIMEOUT)
    }
    #[cfg(target_arch = "wasm32")]
    {
        request
    }
}

impl Backend {
    fn agent_api_url(&self, path: &str) -> String {
        format!(
            "{}workspaces/{}/instance/api/{path}",
            self.base, self.workspace
        )
    }

    /// Reads the native agent catalogue for `directory`, preserving the native order
    /// (default agent first) and fetching missing built-in `build`/`plan` agents as Solid does.
    pub async fn agent_definitions(&self, directory: &str) -> Result<Vec<Agent>> {
        if !valid_id(&self.workspace) || directory.trim().is_empty() || directory.contains('\0') {
            return Err("invalid agent catalog request".into());
        }
        let response = with_timeout(
            self.client
                .get(self.agent_api_url("agent"))
                .query(&[("location[directory]", directory)]),
        )
        .send()
        .await?
        .error_for_status()?;
        let body = read_json_limited(response, AGENT_CATALOG_BYTES).await?;
        let items = body["data"]
            .as_array()
            .or_else(|| body.as_array())
            .ok_or("unexpected agent list response")?;
        if items.len() > MAX_AGENTS {
            return Err("agent list exceeds limit".into());
        }
        let mut agents = Vec::with_capacity(items.len());
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        for row in items {
            if let Some(agent) = parse_agent(row)
                && seen.insert(agent.id.clone())
            {
                agents.push(agent);
            }
        }
        for builtin in BUILTIN_FALLBACKS {
            if seen.contains(*builtin) || agents.len() >= MAX_AGENTS {
                continue;
            }
            if let Ok(resp) = with_timeout(
                self.client
                    .get(self.agent_api_url(&format!("agent/{builtin}")))
                    .query(&[("location[directory]", directory)]),
            )
            .send()
            .await
                && resp.status().is_success()
                && let Ok(val) = read_json_limited(resp, 128 * 1024).await
                && let Some(agent) = parse_agent(&val["data"]).or_else(|| parse_agent(&val))
                && seen.insert(agent.id.clone())
            {
                agents.push(agent);
            }
        }
        Ok(agents)
    }

    /// Switches the active native agent for the bound session (`POST /api/session/:id/agent`).
    pub async fn switch_agent(&self, agent: &str) -> Result<()> {
        let agent = agent.trim();
        if !valid_id(&self.workspace) || !valid_id(&self.session) || !valid_agent_id(agent) {
            return Err("invalid agent switch request".into());
        }
        let response = with_timeout(
            self.client
                .post(self.agent_api_url(&format!("session/{}/agent", self.session)))
                .json(&json!({"agent": agent})),
        )
        .send()
        .await?;
        if !response.status().is_success() {
            return Err(format!("agent switch failed: {}", response.status()).into());
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::http::Http;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn spawn(
        replies: Vec<(&'static str, String)>,
    ) -> (
        Backend,
        Arc<Mutex<Vec<(String, String)>>>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        let handle = thread::spawn(move || {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let head_end = loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break buf.len();
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let line = head.lines().next().unwrap_or("").to_owned();
                let req_body = String::from_utf8_lossy(&buf[head_end..head_end + len]).into_owned();
                seen_c.lock().unwrap().push((line, req_body));
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });
        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c1".into(),
            fresh_mode: false,
        };
        (backend, seen, handle)
    }

    #[test]
    fn agent_catalog_fetches_missing_builtins_and_switches_agent() {
        let (backend, seen, handle) = spawn(vec![
            (
                "200 OK",
                json!({
                    "data": [
                        {"id": "build", "name": "Build", "mode": "primary", "hidden": false, "model": {"providerID": "openai", "id": "gpt-5"}},
                        {"id": "sub", "name": "Sub", "mode": "subagent", "hidden": false}
                    ]
                })
                .to_string(),
            ),
            (
                "200 OK",
                json!({"data": {"id": "plan", "name": "Plan", "mode": "primary", "hidden": false}})
                    .to_string(),
            ),
            ("204 No Content", String::new()),
        ]);

        let list = block_on(backend.agent_definitions("/repo")).unwrap();
        let ids: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["build", "sub", "plan"]);
        assert_eq!(list[0].model.as_ref().unwrap().model_id, "gpt-5");

        let primary: Vec<&str> = selectable_agents(&list, "build", false)
            .into_iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(primary, vec!["build", "plan"]);

        block_on(backend.switch_agent("plan")).unwrap();
        handle.join().unwrap();

        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        assert!(
            reqs[0]
                .0
                .starts_with("GET /workspaces/ws_1/instance/api/agent?")
        );
        assert!(
            reqs[1]
                .0
                .starts_with("GET /workspaces/ws_1/instance/api/agent/plan?")
        );
        assert_eq!(
            reqs[2].0,
            "POST /workspaces/ws_1/instance/api/session/ses_1/agent HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[2].1).unwrap(),
            json!({"agent": "plan"})
        );
    }

    #[test]
    fn agent_switch_does_not_confirm_a_redirect() {
        let (backend, _, handle) = spawn(vec![("307 Temporary Redirect", String::new())]);
        let result = block_on(backend.switch_agent("plan"));
        handle.join().unwrap();
        assert!(result.is_err(), "unexpected confirmation: {result:?}");
    }

    #[test]
    fn selectable_agents_keeps_current_hidden_on_child_session() {
        let agents = vec![
            Agent {
                id: "build".into(),
                name: "Build".into(),
                description: String::new(),
                mode: "primary".into(),
                hidden: false,
                model: None,
            },
            Agent {
                id: "hidden-sub".into(),
                name: "Hidden".into(),
                description: String::new(),
                mode: "subagent".into(),
                hidden: true,
                model: None,
            },
        ];
        let ids: Vec<&str> = selectable_agents(&agents, "hidden-sub", true)
            .into_iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids, vec!["build", "hidden-sub"]);
        assert_eq!(resolve_agent_id(&agents, "Build"), "build");
    }
}
