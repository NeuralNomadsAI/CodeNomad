use std::sync::Arc;

use codenomad_panel_script::{Completer, Data, Method, Services, ViewportSurface, data};

use super::super::{confirmation, viewport_stream};
use super::{
    Lent, LinkTarget, Request,
    actions::{
        LINK_OPEN_COOLDOWN_MS, MAX_CLIPBOARD_BYTES, local_clock_ms, monotonic_ms, valid_http_url,
        valid_workspace_rel_path,
    },
    viewport::{backend_is_local_loopback, strip_host_loopback_endpoints},
};
use crate::platform;

fn name(method: Method) -> &'static str {
    match method {
        Method::ImagesStatus => "images.status",
        Method::ImagesList => "images.list",
        Method::ComposerPrefill => "composer.prefill",
        Method::ConversationStatus => "conversation.status",
        Method::ConversationOpen => "conversation.open",
        Method::ConversationStartNew => "conversation.startNew",
        Method::PreferencesGet => "preferences.get",
        Method::PreferencesSet => "preferences.set",
        Method::WorkItemsList => "workItems.list",
        Method::WorkItemsOpen => "workItems.open",
        Method::WorktreesList => "worktrees.list",
        Method::WorktreesOpen => "worktrees.prepare",
        Method::ViewportState => "viewport.state",
        Method::ViewportFrame => "viewport.frame",
        Method::ViewportInput => "viewport.input",
        Method::NotesGet => "notes.get",
        Method::NotesSet => "notes.set",
        Method::NotesList => "notes.list",
        Method::NotesDelete => "notes.delete",
        Method::NotesOpen => "notes.open",
        Method::PluginGetData => "plugin.getData",
        Method::PluginAction => "plugin.action",
        Method::ClipboardWriteText => "clipboard.writeText",
        Method::LinksOpen => "links.open",
    }
}

impl Services for Lent {
    fn call(&self, method: Method, input: Data, done: Completer) {
        self.follow_session();
        let (backend, id, digest, shared) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
        );
        let (session, wake) = (self.session.borrow().clone(), self.wake.clone());
        if method == Method::WorktreesOpen && session.as_deref().is_none_or(|id| id == "info") {
            done.complete("no-session");
            return;
        }
        if method == Method::ClipboardWriteText {
            let text = input
                .as_str()
                .or_else(|| input.get("text").as_str())
                .map(str::to_owned);
            let Some(text) = text else {
                done.complete("invalid");
                return;
            };
            if text.len() > MAX_CLIPBOARD_BYTES {
                done.complete("too-large");
                return;
            }
            shared
                .requests
                .lock()
                .unwrap()
                .push(Request::CopyText(text, done));
            wake();
            return;
        }
        if method == Method::LinksOpen {
            let url_val = input.get("url");
            let file_val = input.get("file");
            let preview_val = input.get("preview");
            let sidecar_val = input.get("sidecar");
            let present = usize::from(!matches!(url_val, Data::Nil))
                + usize::from(!matches!(file_val, Data::Nil))
                + usize::from(!matches!(preview_val, Data::Nil))
                + usize::from(!matches!(sidecar_val, Data::Nil));
            if present != 1 {
                done.complete("invalid");
                return;
            }
            if let Some(raw_sidecar) = sidecar_val.as_str() {
                let query = raw_sidecar.trim();
                if query.is_empty() || query.len() > 128 {
                    done.complete("invalid");
                    return;
                }
                let query = query.to_owned();
                platform::spawn(async move {
                    match codenomad_client::sidecars::list(&backend).await {
                        Ok(list) => {
                            let found = list
                                .iter()
                                .find(|sc| sc.status.is_running() && sc.id == query)
                                .or_else(|| {
                                    list.iter().find(|sc| {
                                        sc.status.is_running()
                                            && sc.name.eq_ignore_ascii_case(&query)
                                    })
                                })
                                .cloned();
                            if let Some(sidecar) = found {
                                if !shared.closed.load(std::sync::atomic::Ordering::SeqCst) {
                                    shared.requests.lock().unwrap().push(Request::OpenLink(
                                        LinkTarget::Sidecar(Box::new((sidecar, backend))),
                                        done,
                                    ));
                                } else {
                                    done.complete("unavailable");
                                }
                            } else {
                                done.complete("not-found");
                            }
                        }
                        Err(_) => done.complete("unavailable"),
                    }
                    wake();
                });
                return;
            }
            let target = if let Some(raw_url) = url_val.as_str() {
                let Some(url) = valid_http_url(raw_url) else {
                    done.complete("invalid");
                    return;
                };
                let now = monotonic_ms();
                let mut last = shared.last_external_link_ms.lock().unwrap();
                if last.is_some_and(|prev| now.saturating_sub(prev) < LINK_OPEN_COOLDOWN_MS) {
                    done.complete("rate-limited");
                    return;
                }
                *last = Some(now);
                LinkTarget::Url(url)
            } else if let Some(raw_file) = file_val.as_str() {
                let Some(path) = valid_workspace_rel_path(raw_file) else {
                    done.complete("invalid");
                    return;
                };
                let line = match input.get("line") {
                    Data::Nil => None,
                    Data::Integer(n) if *n >= 1 && *n <= 1_000_000 => Some(*n as u32),
                    Data::Number(n)
                        if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 && *n <= 1_000_000.0 =>
                    {
                        Some(*n as u32)
                    }
                    _ => {
                        done.complete("invalid");
                        return;
                    }
                };
                LinkTarget::File { path, line }
            } else if let Some(raw_preview) = preview_val.as_str() {
                let Some(url) = valid_http_url(raw_preview) else {
                    done.complete("invalid");
                    return;
                };
                LinkTarget::Preview(url)
            } else {
                done.complete("invalid");
                return;
            };
            shared
                .requests
                .lock()
                .unwrap()
                .push(Request::OpenLink(target, done));
            wake();
            return;
        }
        if method == Method::ComposerPrefill {
            let text = input.get("text").as_str().unwrap_or_default().to_owned();
            let refs = input.get("refs").to_json();
            let cited = refs.as_array().map_or(0, Vec::len);
            if cited == 0 {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::Prefill(session, text, done));
                wake();
                return;
            }
            // A cited image is written as its path in the project, quoted as code.
            platform::spawn(async move {
                let answer = backend
                    .call_panel_script(
                        &id,
                        &digest,
                        "composer.references",
                        session.as_deref(),
                        refs,
                    )
                    .await
                    .ok();
                let paths: Vec<&str> = answer
                    .as_ref()
                    .and_then(|answer| answer["paths"].as_array())
                    .map(|paths| paths.iter().filter_map(serde_json::Value::as_str).collect())
                    .unwrap_or_default();
                if paths.len() != cited || paths.iter().any(|path| path.contains(['`', '\r', '\n']))
                {
                    done.complete("invalid");
                } else {
                    let mut text = text;
                    for (index, path) in paths.iter().enumerate() {
                        text =
                            text.replace(&format!("{{{{{}}}}}", index + 1), &format!("`{path}`"));
                    }
                    shared
                        .requests
                        .lock()
                        .unwrap()
                        .push(Request::Prefill(session, text, done));
                }
                wake();
            });
            return;
        }
        if method == Method::ViewportInput
            && let Some(response) = self.try_direct_viewport_input(&input, session.as_deref())
        {
            done.complete(response);
            return;
        }
        if method == Method::ViewportFrame {
            self.call_viewport_frame(input, session, done);
            return;
        }
        let shows = matches!(
            method,
            Method::ConversationOpen | Method::ConversationStartNew | Method::NotesOpen
        );
        let is_viewport_state = method == Method::ViewportState;
        // Only the newest state request per integration may (re)open or close its stream: an answer that
        // arrives after a conversation switch is ignored.
        let integration_key = is_viewport_state.then(|| {
            let key = input
                .get("integration")
                .as_str()
                .unwrap_or("default")
                .to_owned();
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            let epoch = &mut epochs.entry(key.clone()).or_default().state;
            *epoch += 1;
            (key, *epoch)
        });
        let stream_session = session.clone();
        let allow_direct = backend_is_local_loopback(&backend);
        let is_viewport_call = matches!(
            method,
            Method::ViewportState | Method::ViewportFrame | Method::ViewportInput
        );
        platform::spawn(async move {
            let mut answer = backend
                .call_panel_script(
                    &id,
                    &digest,
                    name(method),
                    session.as_deref(),
                    input.to_json(),
                )
                .await
                .ok();
            if is_viewport_call
                && !allow_direct
                && let Some(ref mut value) = answer
            {
                strip_host_loopback_endpoints(value);
            }
            if let Some((key, epoch)) = integration_key {
                // Held while the stream opens or closes, so a conversation switch cannot slip in between.
                let mut epochs = shared.viewport_epochs.lock().unwrap();
                if let Some(current) = epochs.get_mut(&key)
                    && current.state == epoch
                {
                    // Frames asked before this answer belong to what it may just have replaced: drop them.
                    current.state += 1;
                    match allow_direct
                        .then_some(())
                        .and_then(|()| answer.as_ref())
                        .and_then(viewport_stream::DirectEndpoint::from_state)
                    {
                        Some(endpoint) => viewport_stream::ensure_connected(
                            &shared,
                            &key,
                            endpoint,
                            stream_session,
                            None,
                            wake.clone(),
                        ),
                        // No stream for this conversation (or no answer): close the previous one so inputs go
                        // through the integration's checks instead of a host it may have detached. With no host
                        // at all, also drop its last picture so the panel shows its own content.
                        None => viewport_stream::close(
                            &shared,
                            &key,
                            answer
                                .as_ref()
                                .is_some_and(|answer| answer["status"] == "unavailable"),
                        ),
                    }
                }
            }
            if shows
                && let Some(session) = answer
                    .as_ref()
                    .and_then(|answer| answer["sessionID"].as_str())
            {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::Show(session.to_owned()));
            }
            if method == Method::WorkItemsOpen
                && let Some(url) = answer
                    .as_ref()
                    .filter(|answer| answer["status"] == "ok")
                    .and_then(|answer| answer["url"].as_str())
                    .filter(|url| url.starts_with("https://"))
            {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::OpenWorkItem(url.into(), done));
                wake();
                return;
            }
            if method == Method::WorktreesOpen {
                if let (Some(answer), Some(session)) = (answer.as_ref(), session)
                    && answer["status"] == "confirm"
                {
                    let pending = confirmation::Pending {
                        backend,
                        package: id,
                        digest,
                        session,
                        target: answer["target"].clone(),
                        plan: answer["plan"].clone(),
                        done,
                    };
                    shared
                        .requests
                        .lock()
                        .unwrap()
                        .push(Request::ConfirmWorktree(pending));
                } else {
                    let status = answer
                        .as_ref()
                        .and_then(|value| value["status"].as_str())
                        .unwrap_or("unavailable");
                    done.complete(status);
                }
                wake();
                return;
            }
            done.complete(answer.as_ref().map_or(Data::Nil, data));
            wake();
        });
    }

    fn format_time(&self, ms: i64, style: &str) -> String {
        if style == "relative" {
            let ts = u64::try_from(ms.max(0)).unwrap_or(0);
            return crate::launcher::recent::format_relative_time(
                ts,
                crate::launcher::recent::now_epoch_ms(),
            );
        }
        let Some((year, month, day, hour, minute)) = local_clock_ms(ms) else {
            return String::new();
        };
        match style {
            "time" => format!("{hour:02}:{minute:02}"),
            "date" => format!("{day:02}/{month:02}/{year:04}"),
            _ => crate::chat::transcript::format_message_timestamp(
                ms as f64,
                crate::strings::format_locale(),
            )
            .unwrap_or_default(),
        }
    }

    fn image(&self, target: &Data, _thumbnail: bool) -> Option<rune::Image> {
        self.follow_session();
        let key = target.get("digest").as_str()?.to_owned();
        if let Some(image) = self.images.borrow_mut().get(&key) {
            return Some(image);
        }
        let mut bytes = self.shared.bytes.lock().unwrap();
        match bytes.get_and_touch(&key) {
            Some(Some(found)) => {
                let image = self.cache.load(found);
                self.images.borrow_mut().insert(key, image.clone());
                Some(image)
            }
            Some(None) => None,
            None => {
                bytes.insert_pending(key.clone());
                let (backend, id, digest, shared) = (
                    self.backend.clone(),
                    self.id.clone(),
                    self.digest.clone(),
                    self.shared.clone(),
                );
                let (session, wake, target) = (
                    self.session.borrow().clone(),
                    self.wake.clone(),
                    target.to_json(),
                );
                platform::spawn(async move {
                    let input = serde_json::json!({ "target": target });
                    let answer = backend
                        .call_panel_script(&id, &digest, "images.read", session.as_deref(), input)
                        .await
                        .ok();
                    let decoded = answer
                        .as_ref()
                        .and_then(|answer| answer["uri"].as_str())
                        .and_then(|uri| {
                            use base64::Engine;
                            base64::engine::general_purpose::STANDARD
                                .decode(uri.split_once(',')?.1)
                                .ok()
                        });
                    if let Some(decoded) = decoded {
                        let current_session = shared.viewport_session.lock().unwrap();
                        if *current_session == session
                            && !shared.closed.load(std::sync::atomic::Ordering::SeqCst)
                        {
                            shared
                                .bytes
                                .lock()
                                .unwrap()
                                .insert_settled(key, Arc::from(decoded));
                            drop(current_session);
                            *shared.arrived.lock().unwrap() = true;
                            wake();
                        }
                    }
                });
                None
            }
        }
    }

    fn viewport_frame(&self, integration: &str) -> Option<ViewportSurface> {
        self.read_viewport_frame(integration)
    }
}
