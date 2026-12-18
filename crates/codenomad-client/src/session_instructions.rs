//! Session instruction synchronization matching `packages/ui/src/stores/session-instructions.ts`.
//!
//! Written before each prompt, slash command, or shell command so OpenCode always has
//! current project placement and voice-mode instructions without a client-side cache.
use crate::{backend::Backend, prompt::PromptError};
use serde_json::json;

pub const PLACEMENT_INSTRUCTION_KEY: &str = "codenomad.session-placement";
pub const VOICE_MODE_INSTRUCTION_KEY: &str = "codenomad.voice-mode";

const PLACEMENT_INSTRUCTION: &str = concat!(
    "This session is being used through CodeNomad. The opened local repository and its Git worktrees form the CodeNomad project. A session's native location is its execution directory; moving between that repository's worktrees keeps it in the same project.\n\n",
    "Creating a worktree and moving a conversation are separate actions. Creating a branch or worktree alone does not move this session. A request to continue this conversation's task in a worktree authorizes changing its native location, unless the user explicitly asks to preserve the current location.\n\n",
    "When working elsewhere, use absolute paths and the tools' working-directory parameter (for example, shell workdir). Read and follow the instructions applicable to the files you edit there.\n\n",
    "Use session_move for an authorized change of the conversation's working context. A one-off command or test in another directory only needs workdir. Never move merely to repair UI classification. Do not independently relocate a child session; moving a session cascades to its same-location children, while CodeNomad's UI handles complete family moves including split-location members.\n\n",
    "An explicit change of attachment becomes the new choice to preserve. Use the destination's exact directory spelling; do not infer a new attachment from the last directory used by a tool.\n\n",
    "Unless the user specifies another destination, create worktrees under the local main checkout's .codenomad/worktrees directory, not recursively beneath the current linked checkout. Use a named branch starting at the current session checkout's HEAD unless another revision or a detached checkout is requested. Uncommitted changes remain in the original worktree. Preserve Git's refusal to reuse a branch checked out elsewhere; never force or reset it to make creation succeed.\n\n",
    "Prefer native worktree operations when available. Native creation can produce a detached checkout: select or create the requested branch with Git without resetting an existing branch. If using Git directly, create an ordinary registered linked worktree, keep .codenomad/worktrees excluded from tracking using Git's resolved info/exclude path, and report its exact directory and branch. CodeNomad discovers registered worktrees regardless of who created them.",
);

const VOICE_MODE_INSTRUCTION: &str = concat!(
    "Voice conversation mode is enabled.\n\n",
    "Prepend your reply with a fenced code block using language `spoken`.\n\n",
    "The `spoken` block should be a concise, natural spoken gist of the full response in 2 to 4 sentences.\n\n",
    "Do not include code, bullet lists, markdown formatting, or long technical detail in the spoken block.\n\n",
    "After the `spoken` block, continue with your normal detailed response.",
);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionInstructions {
    pub voice_mode: bool,
    pub default_worktree_directory: Option<String>,
}

pub fn placement_instruction_value(default_worktree_directory: Option<&str>) -> String {
    match default_worktree_directory.filter(|dir| !dir.is_empty()) {
        Some(dir) => format!(
            "{PLACEMENT_INSTRUCTION}\n\nThe default worktree parent for this CodeNomad project is: {dir}"
        ),
        None => PLACEMENT_INSTRUCTION.to_owned(),
    }
}

pub fn voice_mode_instruction_value() -> &'static str {
    VOICE_MODE_INSTRUCTION
}

impl Backend {
    fn instruction_entry_url(&self, key: &str) -> Result<String, PromptError> {
        if self.client.server_identity_mismatch()
            || !crate::history::valid_id(&self.workspace)
            || !crate::history::valid_id(&self.session)
            || key.is_empty()
            || key.contains('/')
        {
            return Err(PromptError::Rejected);
        }
        Ok(format!(
            "{}workspaces/{}/instance/api/experimental/session/{}/instructions/entries/{key}",
            self.base, self.workspace, self.session
        ))
    }

    fn apply_instruction_scope(
        &self,
        mut request: crate::http::RequestBuilder,
    ) -> crate::http::RequestBuilder {
        #[cfg(not(target_arch = "wasm32"))]
        {
            request = request.timeout(crate::http::REQUEST_TIMEOUT);
        }
        if let Some(directory) = &self.session_directory {
            request = request.query(&[("directory", directory.as_str())]).header(
                "x-codenomad-session-directory",
                crate::backend::percent_encode_header(directory),
            );
        }
        request
    }

    pub async fn put_instruction_entry(&self, key: &str, value: &str) -> Result<(), PromptError> {
        let url = self.instruction_entry_url(key)?;
        let request = self
            .apply_instruction_scope(self.client.put(url))
            .json(&json!({ "value": value }));
        let stage = if key == PLACEMENT_INSTRUCTION_KEY {
            "Placement instruction PUT"
        } else {
            "Voice instruction PUT"
        };
        let response = request.send().await.map_err(|error| {
            eprintln!("{stage} failed (timeout={})", error.is_timeout());
            PromptError::Rejected
        })?;
        if response.status().is_success() {
            return Ok(());
        }
        eprintln!("{stage} failed: HTTP {}", response.status().as_u16());
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            Err(PromptError::AuthenticationRequired {
                before_dispatch: true,
            })
        } else {
            Err(PromptError::Rejected)
        }
    }

    pub async fn delete_instruction_entry(&self, key: &str) -> Result<(), PromptError> {
        let url = self.instruction_entry_url(key)?;
        let request = self.apply_instruction_scope(self.client.delete(url));
        let response = request.send().await.map_err(|_| PromptError::Rejected)?;
        if response.status().is_success() {
            Ok(())
        } else if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            Err(PromptError::AuthenticationRequired {
                before_dispatch: true,
            })
        } else {
            Err(PromptError::Rejected)
        }
    }

    /// Synchronizes `codenomad.voice-mode` (best-effort, never blocks send) and
    /// `codenomad.session-placement` (awaited before send), matching Solid
    /// `syncSessionInstructions`.
    pub async fn sync_session_instructions(
        &self,
        instructions: &SessionInstructions,
    ) -> Result<(), PromptError> {
        self.sync_admitted_instructions(instructions, || true).await
    }

    pub(crate) async fn sync_admitted_instructions(
        &self,
        instructions: &SessionInstructions,
        admitted: impl FnOnce() -> bool,
    ) -> Result<(), PromptError> {
        if instructions.voice_mode {
            let _ = self
                .put_instruction_entry(VOICE_MODE_INSTRUCTION_KEY, VOICE_MODE_INSTRUCTION)
                .await;
        } else {
            let _ = self
                .delete_instruction_entry(VOICE_MODE_INSTRUCTION_KEY)
                .await;
        }
        let placement =
            placement_instruction_value(instructions.default_worktree_directory.as_deref());
        if !admitted() {
            return Err(PromptError::Rejected);
        }
        self.put_instruction_entry(PLACEMENT_INSTRUCTION_KEY, &placement)
            .await
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        time::Duration,
    };

    #[derive(Clone, Debug)]
    struct Recorded {
        request_line: String,
        body: String,
    }

    fn spawn_server(
        responses: Vec<(&'static str, &'static str)>,
    ) -> (
        std::net::SocketAddr,
        Arc<Mutex<Vec<Recorded>>>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let recorded_srv = recorded.clone();
        let handle = std::thread::spawn(move || {
            for (status, reply_body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]).into_owned();
                        let content_len = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + content_len {
                            let request_line = head.lines().next().unwrap_or("").to_owned();
                            let body =
                                String::from_utf8_lossy(&raw[pos + 4..pos + 4 + content_len])
                                    .into_owned();
                            recorded_srv
                                .lock()
                                .unwrap()
                                .push(Recorded { request_line, body });
                            break;
                        }
                    }
                }
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                    reply_body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (addr, recorded, handle)
    }

    fn test_backend(addr: std::net::SocketAddr, dir: Option<&str>) -> Backend {
        Backend {
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: dir.map(str::to_owned),
            ..Backend::unauthenticated(&format!("http://{addr}/")).unwrap()
        }
    }

    #[test]
    fn sync_writes_voice_put_and_placement_with_worktree_parent() {
        let (addr, recorded, handle) = spawn_server(vec![("200 OK", "{}"), ("200 OK", "{}")]);
        let backend = test_backend(addr, Some("/repo/wt"));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(backend.sync_session_instructions(&SessionInstructions {
            voice_mode: true,
            default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
        }))
        .expect("instruction sync must succeed");
        handle.join().unwrap();

        let calls = recorded.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert!(
            calls[0].request_line.starts_with(
                "PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode?directory=%2Frepo%2Fwt "
            ),
            "unexpected voice call: {}",
            calls[0].request_line
        );
        let voice_json: Value = serde_json::from_str(&calls[0].body).unwrap();
        assert_eq!(voice_json["value"], VOICE_MODE_INSTRUCTION);

        assert!(
            calls[1].request_line.starts_with(
                "PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement?directory=%2Frepo%2Fwt "
            ),
            "unexpected placement call: {}",
            calls[1].request_line
        );
        let placement_json: Value = serde_json::from_str(&calls[1].body).unwrap();
        let placement_val = placement_json["value"].as_str().unwrap();
        assert!(placement_val.starts_with(PLACEMENT_INSTRUCTION));
        assert!(placement_val.ends_with(
            "The default worktree parent for this CodeNomad project is: /repo/.codenomad/worktrees"
        ));
    }

    #[test]
    fn sync_deletes_voice_when_disabled_and_ignores_voice_errors() {
        let (addr, recorded, handle) =
            spawn_server(vec![("500 Internal Server Error", "{}"), ("200 OK", "{}")]);
        let backend = test_backend(addr, None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(backend.sync_session_instructions(&SessionInstructions {
            voice_mode: false,
            default_worktree_directory: None,
        }))
        .expect("voice DELETE failure must not block placement sync");
        handle.join().unwrap();

        let calls = recorded.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].request_line.starts_with(
            "DELETE /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode "
        ));
        assert!(calls[1].request_line.starts_with(
            "PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement "
        ));
        let placement_json: Value = serde_json::from_str(&calls[1].body).unwrap();
        assert_eq!(placement_json["value"], PLACEMENT_INSTRUCTION);
    }

    #[test]
    fn placement_failure_propagates_before_dispatch_error() {
        let (addr, _, handle) = spawn_server(vec![("200 OK", "{}"), ("401 Unauthorized", "{}")]);
        let backend = test_backend(addr, None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = rt
            .block_on(backend.sync_session_instructions(&SessionInstructions {
                voice_mode: false,
                default_worktree_directory: None,
            }))
            .unwrap_err();
        handle.join().unwrap();
        assert_eq!(
            err,
            PromptError::AuthenticationRequired {
                before_dispatch: true
            }
        );
    }

    #[test]
    fn prompt_slash_and_shell_receipts_sync_instructions_before_dispatch() {
        let (addr, recorded, handle) = spawn_server(vec![
            // Prompt: voice PUT, placement PUT, prompt POST
            ("200 OK", "{}"),
            ("200 OK", "{}"),
            ("200 OK", r#"{"data":{"id":"msg_p1","sessionID":"ses_1"}}"#),
            // Slash: voice DELETE, placement PUT, command POST
            ("200 OK", "{}"),
            ("200 OK", "{}"),
            ("204 No Content", ""),
            // Shell: voice PUT, placement PUT, shell POST
            ("200 OK", "{}"),
            ("200 OK", "{}"),
            ("204 No Content", ""),
            // Failed placement blocks prompt POST
            ("200 OK", "{}"),
            ("500 Internal Server Error", "{}"),
        ]);
        let backend = test_backend(addr, None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (ev_tx, ev_rx) = crate::bounded(16);
        let wake: crate::Wake = Arc::new(|| {});
        let wire = crate::stream::State::default();

        let prompt_receipt = rt.block_on(crate::recovery::receipts::prompt(
            &backend,
            &ev_tx,
            &wake,
            &wire,
            true,
            "msg_p1",
            &crate::prompt::Prompt {
                id: Some("msg_p1".into()),
                text: "hello".into(),
                instructions: Some(SessionInstructions {
                    voice_mode: true,
                    default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
                }),
                ..Default::default()
            },
        ));
        assert!(matches!(
            prompt_receipt,
            crate::recovery::receipts::PromptReceipt::Outcome(
                crate::transport::PromptOutcome::Confirmed(ref id)
            ) if id == "msg_p1"
        ));

        let slash_receipt = rt.block_on(crate::recovery::receipts::slash(
            &backend,
            &ev_tx,
            &wake,
            &wire,
            true,
            "msg_c1".into(),
            "review".into(),
            "src".into(),
            Some(&SessionInstructions {
                voice_mode: false,
                default_worktree_directory: None,
            }),
        ));
        assert!(matches!(
            slash_receipt,
            crate::recovery::receipts::SlashReceipt::Settled { unconfirmed: false }
        ));
        assert!(matches!(
            ev_rx.try_recv().unwrap(),
            crate::transport::Event::PromptAcknowledged {
                attempted,
                outcome: crate::transport::PromptOutcome::Confirmed(_),
            } if attempted == "msg_c1"
        ));

        let shell_settlement = rt.block_on(crate::recovery::receipts::shell(
            &backend,
            "msg_s1",
            "echo hi",
            Some(&SessionInstructions {
                voice_mode: true,
                default_worktree_directory: None,
            }),
        ));
        assert!(matches!(
            shell_settlement,
            crate::recovery::receipts::ShellSettlement::Outcome(
                crate::transport::PromptOutcome::Confirmed(ref id)
            ) if id == "msg_s1"
        ));

        let failed_prompt = rt.block_on(crate::recovery::receipts::prompt(
            &backend,
            &ev_tx,
            &wake,
            &wire,
            true,
            "msg_p2",
            &crate::prompt::Prompt {
                id: Some("msg_p2".into()),
                text: "blocked".into(),
                instructions: Some(SessionInstructions {
                    voice_mode: false,
                    default_worktree_directory: None,
                }),
                ..Default::default()
            },
        ));
        assert!(matches!(
            failed_prompt,
            crate::recovery::receipts::PromptReceipt::Outcome(
                crate::transport::PromptOutcome::Rejected
            )
        ));

        handle.join().unwrap();
        let lines: Vec<String> = recorded
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.request_line.clone())
            .collect();
        assert_eq!(lines.len(), 11);
        assert!(lines[0].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode "));
        assert!(lines[1].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement "));
        assert!(lines[2].starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/prompt "));
        assert!(lines[3].starts_with("DELETE /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode "));
        assert!(lines[4].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement "));
        assert!(lines[5].starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/command "));
        assert!(lines[6].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode "));
        assert!(lines[7].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement "));
        assert!(lines[8].starts_with("POST /workspaces/ws_1/instance/api/session/ses_1/shell "));
        assert!(lines[9].starts_with("DELETE /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.voice-mode "));
        assert!(lines[10].starts_with("PUT /workspaces/ws_1/instance/api/experimental/session/ses_1/instructions/entries/codenomad.session-placement "));
    }
}
