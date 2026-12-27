use super::{Channel, DETACHED_ERROR, Duration, Instant, MAX_PENDING, Queued, Reply, Uuid, Value, oneshot};

pub(super) struct Pending {
    pub(super) tx: oneshot::Sender<Result<Value, String>>,
    // Only the desktop installer may extend its deadline while downloading.
    download: Option<(Instant, Duration)>,
}

struct PendingGuard<'a> {
    channel: &'a Channel,
    id: Uuid,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.channel.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.pending.remove(&self.id);
        state.queue.retain(|item| item.id != self.id);
    }
}

impl Channel {
    pub(in super::super) async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = Uuid::new_v4();
        let (tx, mut rx) = oneshot::channel();
        let mut expires = Instant::now() + timeout;
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !state.attached() {
                return Err(DETACHED_ERROR.into());
            }
            if state.pending.len() >= MAX_PENDING {
                return Err("Too many pending native requests".into());
            }
            let deadline_ms = std::time::SystemTime::now()
                .checked_add(timeout)
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
            let download = (method == "desktop.update" && !params.is_null()).then_some((expires, timeout));
            state.pending.insert(id, Pending { tx, download });
            state.queue.push_back(Queued { id, method: method.to_owned(), params, deadline_ms, expires });
        }
        self.wake.notify_one();
        let _guard = PendingGuard { channel: self, id };
        loop {
            if let Ok(result) = tokio::time::timeout_at(expires, &mut rx).await {
                return result.unwrap_or_else(|_| Err(DETACHED_ERROR.into()));
            }
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            // A final reply can take the sender just as the old timer fires.
            // Let that sender finish instead of reporting a false timeout.
            let Some(pending) = state.pending.get(&id) else { break };
            match pending.download {
                Some((until, _)) if until > Instant::now() => expires = until,
                _ => {
                    state.pending.remove(&id);
                    return Err(format!("Native request timed out: {method}"));
                }
            }
        }
        rx.await.unwrap_or_else(|_| Err(DETACHED_ERROR.into()))
    }

    pub(in super::super) fn deliver(&self, id: Uuid, reply: Reply) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let std::collections::hash_map::Entry::Occupied(mut entry) = state.pending.entry(id) else { return false };
        let pending = entry.get_mut();
        let now = Instant::now();
        if pending.download.is_some_and(|(until, _)| now >= until) {
            return false;
        }
        let result = match reply {
            Reply::Downloading => {
                let Some((until, timeout)) = &mut pending.download else { return false };
                *until = now + *timeout;
                return true;
            }
            Reply::Ok { value } => Ok(value),
            Reply::Error { message } => Err(message),
        };
        let pending = entry.remove();
        state.last_seen = Some(now);
        drop(state);
        pending.tx.send(result).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_late_install_reply_cannot_acknowledge_an_expired_request() {
        let channel = Channel::default();
        let (tx, receiver) = oneshot::channel();
        let id = Uuid::new_v4();
        channel.inner.lock().unwrap().pending.insert(id, Pending { tx, download: None });
        drop(receiver);
        assert!(!channel.deliver(id, Reply::Ok { value: json!({"restarting":true}) }));
    }

    #[test]
    fn an_expired_download_cannot_renew_even_before_the_timer_runs() {
        let channel = Channel::default();
        let (tx, mut rx) = oneshot::channel();
        let id = Uuid::new_v4();
        let download = Some((Instant::now(), Duration::from_secs(180)));
        channel.inner.lock().unwrap().pending.insert(id, Pending { tx, download });
        assert!(!channel.deliver(id, Reply::Downloading));
        assert!(!channel.deliver(id, Reply::Ok { value: json!({"restarting":true}) }));
        assert!(matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        channel.detach();
        assert_eq!(rx.try_recv().unwrap(), Err(DETACHED_ERROR.into()));
        assert!(!channel.deliver(id, Reply::Downloading));
    }

    #[tokio::test(start_paused = true)]
    async fn download_progress_keeps_only_the_live_installation_pending() {
        let channel = Channel::default();
        channel.inner.lock().unwrap().active_polls = 1;
        let request = |params| channel.request("desktop.update", params, Duration::from_secs(180));
        let download = async {
            let id = channel.inner.lock().unwrap().queue.front().unwrap().id;
            for _ in 0..4 {
                tokio::time::advance(Duration::from_secs(80)).await;
                assert!(channel.deliver(id, Reply::Downloading));
            }
            assert!(channel.deliver(id, Reply::Ok { value: json!("installed") }));
            assert!(!channel.deliver(id, Reply::Downloading));
        };
        assert_eq!(tokio::join!(biased; request(json!({"version":"2.2.0"})), download).0, Ok(json!("installed")));
        for params in [Value::Null, json!({"version":"2.2.0"})] {
            let check = params.is_null();
            let idle = async {
                let id = channel.inner.lock().unwrap().queue.front().unwrap().id;
                if check {
                    assert!(!channel.deliver(id, Reply::Downloading));
                }
                id
            };
            let (result, id) = tokio::join!(biased; request(params), idle);
            assert!(result.is_err());
            assert!(!channel.deliver(id, Reply::Downloading));
            assert!(!channel.deliver(id, Reply::Ok { value: json!("late") }));
        }
    }
}
