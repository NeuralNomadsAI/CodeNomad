use super::fence::window_metadata;
use super::{
    Backend, ColdPlacementChanged, FAST_TAIL_LIMIT, HISTORY_PLACEMENT_HEADER, PrefetchedTailPage,
    PrefetchedWindowOutcome, PrefetchedWindowPage, WindowFence, WindowMetadata, history_stamp,
    history_stamp_header, read_json, read_json_limited,
};
use crate::history::{self, Page, Result};
use reqwest::Response;
use serde_json::{Value, json};

const DEFERRED_MEDIA_HEADER: &str = "x-codenomad-media";
const DEFERRED_MEDIA_VALUE: &str = "deferred";
/// The one wider read of the last messages, when a staged undo takes most of the fast tail.
const UNDONE_TAIL_LIMIT: usize = 100;

impl Backend {
    async fn window_response(
        &self,
        target: &Value,
        prefetch: bool,
        filter: Option<String>,
    ) -> Result<Response> {
        let mut request = self
            .client
            .post(format!(
                "{}api/workspaces/{}/session-history/window",
                self.base, self.workspace
            ))
            .header(
                "x-codenomad-user-files",
                crate::attachments::USER_FILES_REFERENCE,
            )
            .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
            .json(&json!({"sessionID":self.session,"target":target}));
        if let Some(filter) = filter {
            request = request.header("x-codenomad-window-filter", filter);
        }
        let awaited = self.client.read_proof().and_then(|proof| proof.awaited());
        if prefetch || awaited.is_some() {
            request = request.header(HISTORY_PLACEMENT_HEADER, "1");
        }
        let response = request.send().await?.error_for_status()?;
        if let Some(awaited) = awaited
            && let Some(stamp) = history_stamp_header(&response)
        {
            let _ = awaited.set(stamp.to_owned());
        }
        Ok(response)
    }

    async fn read_latest_window(&self) -> Result<(Option<String>, Page, WindowMetadata)> {
        let target = json!({"kind":"latest"});
        let filter = self.client.window_filter();
        let response = self.window_response(&target, true, filter).await?;
        let stamp = history_stamp_header(&response).map(str::to_owned);
        let value = read_json_limited(response, history::WINDOW_BYTES).await?;
        self.note_unreadable(&value);
        let metadata = window_metadata(&value);
        let page = history::decode_target(value, &target)?;
        Ok((stamp, page, metadata))
    }

    pub async fn prefetch_window_for(
        &self,
        fence: &WindowFence,
    ) -> Option<PrefetchedWindowOutcome> {
        if !fence.placement.is_current() || fence.was_observed() && !fence.is_current() {
            return None;
        }
        futures_lite::future::race(
            async {
                match self.read_latest_window().await {
                    Ok((Some(stamp), page, metadata)) => {
                        Some(PrefetchedWindowOutcome::Page(PrefetchedWindowPage {
                            stamp,
                            page,
                            metadata,
                        }))
                    }
                    Err(error) if error.is::<history::HistoryUnavailable>() => {
                        Some(PrefetchedWindowOutcome::Unavailable)
                    }
                    Ok((None, _, _)) | Err(_) => None,
                }
            },
            async {
                fence.changed().await;
                None
            },
        )
        .await
        .filter(|_| fence.placement.is_current())
    }

    /// Stage-1 fast tail preview via native `GET /api/session/:id/message?limit=N&order=desc`.
    /// Bypasses the session-pruning plugin readiness wait so cold switches paint the visible
    /// bottom viewport immediately while Stage-2 (`prefetch_window_for`) backfills the full
    /// authoritative window in parallel. Never claims emptiness; returns `None` when empty or
    /// invalidated.
    pub async fn prefetch_fast_tail(&self, fence: &WindowFence) -> Option<PrefetchedTailPage> {
        self.tail_page(FAST_TAIL_LIMIT, fence).await
    }

    async fn tail_page(&self, limit: usize, fence: &WindowFence) -> Option<PrefetchedTailPage> {
        // Fence only on the structural HistoryFence (revert/prune/move/disconnect), not on
        // live streaming deltas: Stage-1 fast_tail paints the bottom rows immediately while
        // the live reader synchronizes the full authoritative window.
        if !fence.placement.is_current() {
            return None;
        }
        let value = self.native_tail(limit).await.ok()?;
        if !fence.placement.is_current() {
            return None;
        }
        PrefetchedTailPage::from_native_value(value, limit)
    }

    /// The one wider read of the last messages, when `boundary` is already known to take most of
    /// the fast tail.
    pub async fn prefetch_behind_undo(
        &self,
        boundary: String,
        fence: &WindowFence,
    ) -> Option<PrefetchedTailPage> {
        let mut tail = self.tail_page(UNDONE_TAIL_LIMIT, fence).await?;
        tail.revert_boundary = Some(boundary);
        Some(tail)
    }

    /// The fast tail of a conversation whose window cannot be read: no placement proof says what
    /// is undone, so the session does.
    pub async fn prefetch_last_messages(&self, fence: &WindowFence) -> Option<PrefetchedTailPage> {
        let tail = self.last_messages(FAST_TAIL_LIMIT, fence).await?;
        if !tail.short_of_undo(None) {
            return Some(tail);
        }
        // The undone messages fill the tail: read behind them.
        let wider = self.last_messages(UNDONE_TAIL_LIMIT, fence).await;
        Some(wider.unwrap_or(tail))
    }

    async fn last_messages(&self, limit: usize, fence: &WindowFence) -> Option<PrefetchedTailPage> {
        // The boundary is read after the rows: a revert in between then hides them.
        let mut tail = self.tail_page(limit, fence).await?;
        let session = self.read_activity_session(false).await.ok()?;
        if !fence.placement.is_current() {
            return None;
        }
        tail.revert_boundary = session["revert"]["messageID"].as_str().map(str::to_owned);
        Some(tail)
    }

    async fn native_tail(&self, limit: usize) -> Result<Value> {
        let response = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/session/{}/message",
                self.base, self.workspace, self.session
            ))
            .query(&[("limit", limit.to_string()), ("order", "desc".into())])
            .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
            .send()
            .await?
            .error_for_status()?;
        read_json_limited(response, history::WINDOW_BYTES).await
    }

    /// The history window omits what OpenCode is still writing. Take it from the native tail, or
    /// leave the page as it is: the text comes back whole when the reply ends.
    pub(crate) async fn complete_open_reply(&self, page: &mut Page) {
        const LIMIT: usize = 4;
        const WAIT: std::time::Duration = std::time::Duration::from_secs(2);
        if page.newer.is_some()
            || !page
                .rows
                .iter()
                .rfind(|row| row.role == "assistant")
                .is_some_and(|row| !row.completed)
        {
            return;
        }
        if let Some(Ok(value)) = crate::runtime::timeout(WAIT, self.native_tail(LIMIT)).await
            && let Ok((native, _)) = history::decode_tail_messages(value, LIMIT)
        {
            crate::content::merge_page_if_needed(&native, &mut page.rows);
        }
    }

    pub async fn page(&self, target: Value) -> Result<Page> {
        let (page, errors) = self.read_window(target).await?;
        errors.publish(self);
        Ok(page)
    }

    pub(crate) async fn read_window(&self, target: Value) -> Result<(Page, WindowMetadata)> {
        // Match the broker's window envelope; other endpoints retain their own limits.
        let value = read_json_limited(
            self.window_response(&target, false, self.client.window_filter())
                .await?,
            history::WINDOW_BYTES,
        )
        .await?;
        self.note_unreadable(&value);
        let metadata = window_metadata(&value);
        let page = history::decode_target(value, &target)?;
        Ok((page, metadata))
    }

    /// [`Self::page`] for an action on what is stored: whatever `Message content` hides, only system
    /// messages are left out. Every reply stays, and a filtered window trims itself to its byte
    /// budget where an unfiltered one is refused whole.
    pub(crate) async fn stored_page(&self, target: Value) -> Result<Page> {
        let filter = Some("system=1".into());
        let response = self.window_response(&target, false, filter).await?;
        let value = read_json_limited(response, history::WINDOW_BYTES).await?;
        history::decode_target(value, &target)
    }

    /// Why this workspace's history can never be read, as its last window said.
    pub fn history_unreadable(&self) -> Option<history::Unreadable> {
        self.client.history_unreadable(&self.workspace)
    }

    /// A lost connection may come back to another OpenCode or CodeNomad.
    pub(crate) fn forget_history_unreadable(&self) {
        self.client.set_history_unreadable(&self.workspace, None);
    }

    fn note_unreadable(&self, window: &Value) {
        let cause = history::Unreadable::of(window);
        self.client.set_history_unreadable(&self.workspace, cause);
    }

    pub(crate) async fn page_raw_tools(
        &self,
        target: Value,
    ) -> Result<(Vec<(String, Vec<Value>)>, Option<Value>)> {
        let mut v = read_json_limited(
            self.client
                .post(format!(
                    "{}api/workspaces/{}/session-history/window",
                    self.base, self.workspace
                ))
                .header(
                    "x-codenomad-user-files",
                    crate::attachments::USER_FILES_REFERENCE,
                )
                .header(DEFERRED_MEDIA_HEADER, DEFERRED_MEDIA_VALUE)
                .json(&json!({"sessionID":self.session,"target":target}))
                .send()
                .await?
                .error_for_status()?,
            history::WINDOW_BYTES,
        )
        .await?;
        if v["status"] != "window" {
            return Err("history unavailable or anchor changed".into());
        }
        let newer = history::cursor(&v["newer"], "after")?;
        if v["latest"].as_bool() != Some(newer.is_none()) {
            return Err("inconsistent latest marker".into());
        }
        let rows = v["messages"]
            .as_array_mut()
            .filter(|rows| rows.len() <= 200)
            .ok_or("invalid history window")?;
        let mut out = Vec::new();
        for row in rows.iter_mut() {
            let row_id = row["id"]
                .as_str()
                .filter(|id| history::valid_id(id))
                .ok_or("invalid history row id")?
                .to_owned();
            let Some(parts) = row["content"].as_array_mut() else {
                continue;
            };
            let mut tools = Vec::new();
            for part in parts.iter_mut() {
                if part["type"] == "tool" {
                    let mut raw = std::mem::take(part);
                    if let Some(items) = raw
                        .get_mut("state")
                        .and_then(|state| state.get_mut("content"))
                        .and_then(Value::as_array_mut)
                    {
                        for item in items.iter_mut() {
                            if matches!(item["type"].as_str(), Some("image" | "file"))
                                && let Some(obj) = item.as_object_mut()
                            {
                                obj.remove("data");
                                obj.remove("uri");
                                obj.remove("url");
                            }
                        }
                    }
                    tools.push(raw);
                }
            }
            if !tools.is_empty() {
                out.push((row_id, tools));
            }
        }
        Ok((out, newer))
    }

    pub async fn empty(&self) -> Result<Page> {
        let page = self.page(json!({"kind":"latest"})).await?;
        if !page.rows.is_empty() {
            return Err("fresh-session mode requires an empty session".into());
        }
        Ok(page)
    }

    pub(crate) async fn read_activity_session(&self, check_placement: bool) -> Result<Value> {
        let mut request = self.client.get(format!(
            "{}workspaces/{}/instance/api/session/{}",
            self.base, self.workspace, self.session
        ));
        if check_placement {
            request = request.header("x-codenomad-session-placement", "1");
        }
        let response = request.send().await?;
        if check_placement && response.status() == reqwest::StatusCode::FORBIDDEN {
            let body = read_json(response).await?;
            if body["reason"] == "session_located_elsewhere" {
                return Err(ColdPlacementChanged.into());
            }
            return Err("session activity unavailable".into());
        }
        let mut state = read_json(response.error_for_status()?).await?;
        Ok(state.get_mut("data").map(Value::take).unwrap_or(state))
    }

    fn apply_running(page: &mut Page, native: &Value) {
        if let Some(busy) = native["time"]["busy"].as_f64() {
            page.running = busy > native["time"]["idle"].as_f64().unwrap_or(0.0);
        }
    }

    pub(crate) async fn read_running(&self, page: &mut Page) -> Result<()> {
        Self::apply_running(page, &self.read_activity_session(false).await?);
        Ok(())
    }

    pub async fn restore(&self, first: Option<&str>) -> Result<Page> {
        self.restore_floor(first, 0).await
    }

    pub(crate) async fn restore_floor(&self, first: Option<&str>, min_rows: usize) -> Result<Page> {
        let mut result = if let Some(first) = first {
            match self.page(json!({"kind":"around","messageID":first})).await {
                Ok(mut page) => {
                    if trim_restored_prefix(&mut page, first, min_rows) {
                        page
                    } else {
                        self.page(json!({"kind":"latest"})).await?
                    }
                }
                Err(error) if error.is::<history::AnchorMissing>() => {
                    self.page(json!({"kind":"latest"})).await?
                }
                Err(error) => return Err(error),
            }
        } else {
            self.page(json!({"kind":"latest"})).await?
        };
        let mut cursors = std::collections::HashSet::new();
        for _ in 0..16 {
            let Some(target) = result.newer.clone() else {
                self.read_running(&mut result).await?;
                return Ok(result);
            };
            if !cursors.insert(target.to_string()) {
                return Err("history cursor did not advance".into());
            }
            let next = self.page(target).await?;
            let joined = match history::join(&result.rows, &next.rows) {
                Err(error)
                    if error.is::<history::ReasoningLimit>()
                        || error.is::<history::ResidentLimit>() =>
                {
                    let mut latest = self.page(json!({"kind":"latest"})).await?;
                    self.read_running(&mut latest).await?;
                    return Ok(latest);
                }
                result => result?,
            };
            if joined.len() <= result.rows.len() {
                return Err("history page did not advance".into());
            }
            result.rows = joined;
            result.newer = next.newer;
            result.running = next.running;
            result.user_file_references &= next.user_file_references;
        }
        Err("recovery page budget reached".into())
    }

    pub(crate) async fn reading_window(
        &self,
        target: &crate::recovery::demand::Target,
    ) -> Result<(Page, WindowMetadata)> {
        use crate::recovery::demand::Target;
        let request = match target {
            Target::Latest | Target::JumpLatest => json!({"kind":"latest"}),
            Target::Oldest => json!({"kind":"oldest"}),
            Target::AwaitAnchor => return Err("awaiting an explicit history anchor".into()),
            Target::Around(id) => json!({"kind":"around", "messageID":id}),
        };
        let (mut page, errors) = match (target, self.read_window(request).await) {
            (Target::Around(_), Err(error)) if error.is::<history::AnchorMissing>() => {
                self.read_window(json!({"kind":"latest"})).await?
            }
            (Target::Around(id), Ok((page, _))) if !page.rows.iter().any(|row| &row.id == id) => {
                return Err("resident anchor missing".into());
            }
            (_, result) => result?,
        };
        if matches!(target, Target::Oldest) && page.older.is_some() {
            return Err("oldest history has an older cursor".into());
        }
        self.read_running(&mut page).await?;
        Ok((page, errors))
    }

    pub(crate) async fn confirm_prefetched_window(
        &self,
        mut window: PrefetchedWindowPage,
        fence: &WindowFence,
    ) -> Result<Option<Page>> {
        let native = self.check_cold_placement().await.inspect_err(|error| {
            if error.is::<ColdPlacementChanged>() {
                fence.invalidate();
            }
        })?;
        if window.stamp != history_stamp(&native) {
            fence.invalidate();
            return Ok(None);
        }
        if fence.is_current() {
            Self::apply_running(&mut window.page, &native);
            window.metadata.publish(self);
            Ok(Some(window.page))
        } else {
            Ok(None)
        }
    }

    pub(crate) async fn cold_latest(&self) -> Result<Page> {
        let (window, placement) =
            futures_lite::future::zip(self.read_latest_window(), self.check_cold_placement()).await;
        let (stamp, mut page, metadata, native) = match (window, placement) {
            (_, Err(error)) if error.is::<ColdPlacementChanged>() => return Err(error),
            (Err(error), _) if crate::http::authentication_expired(&error) => return Err(error),
            (_, Err(error)) if crate::http::authentication_expired(&error) => return Err(error),
            (Ok((stamp, page, metadata)), Ok(native)) => (stamp, page, metadata, native),
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        if stamp.is_some_and(|stamp| stamp != history_stamp(&native)) {
            return Err("history unavailable or anchor changed".into());
        }
        Self::apply_running(&mut page, &native);
        metadata.publish(self);
        Ok(page)
    }

    async fn check_cold_placement(&self) -> Result<Value> {
        let native = self.read_activity_session(true).await?;
        let location = &native["location"];
        if native["id"] != self.session
            || location.get("workspaceID").is_some()
            || !self
                .session_directory
                .as_deref()
                .zip(location["directory"].as_str())
                .is_some_and(|(bound, seen)| crate::server_path::same(bound, seen))
        {
            return Err(ColdPlacementChanged.into());
        }
        Ok(native)
    }
}

fn trim_restored_prefix(page: &mut Page, first: &str, min_rows: usize) -> bool {
    let Some(index) = page.rows.iter().position(|row| row.id == first) else {
        return false;
    };
    let keep_from = if page.newer.is_none() && page.rows.len() - index < min_rows {
        page.rows.len().saturating_sub(min_rows)
    } else {
        index
    };
    page.rows.drain(..keep_from);
    if keep_from > 0 {
        let head = page.rows[0].id.clone();
        page.older = Some(json!({"kind":"before","messageID":head}));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(ids: &[&str], older: Option<Value>, newer: Option<Value>) -> Page {
        let rows = ids
            .iter()
            .map(|id| {
                history::decode_message(&json!({"id": id, "type": "user", "text": id}))
                    .unwrap()
                    .into()
            })
            .collect();
        Page {
            rows,
            older,
            newer,
            running: false,
            user_file_references: true,
        }
    }

    fn ids(page: &Page) -> Vec<&str> {
        page.rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn trim_restored_prefix_handles_newer_steady_and_undo_shrink_cases() {
        // 1. newer.is_some() still drains ..index and sets older to before(first).
        let mut p1 = page(
            &["m0", "m1", "m2", "m3"],
            Some(json!({"kind":"before","messageID":"m0"})),
            Some(json!({"kind":"after","messageID":"m3"})),
        );
        assert!(trim_restored_prefix(&mut p1, "m2", 10));
        assert_eq!(ids(&p1), ["m2", "m3"]);
        assert_eq!(p1.older, Some(json!({"kind":"before","messageID":"m2"})));

        // 2. newer.is_none() without shrink still drains ..index.
        let mut p2 = page(
            &["m0", "m1", "m2", "m3", "m4"],
            Some(json!({"kind":"before","messageID":"m0"})),
            None,
        );
        assert!(trim_restored_prefix(&mut p2, "m2", 3));
        assert_eq!(ids(&p2), ["m2", "m3", "m4"]);
        assert_eq!(p2.older, Some(json!({"kind":"before","messageID":"m2"})));

        // 3. newer.is_none() after undo with total <= min_rows keeps full prefix and server older.
        let server_older = Some(json!({"kind":"before","messageID":"m0"}));
        let mut p3 = page(&["m0", "m1", "m2", "m3", "m4"], server_older.clone(), None);
        assert!(trim_restored_prefix(&mut p3, "m3", 6));
        assert_eq!(ids(&p3), ["m0", "m1", "m2", "m3", "m4"]);
        assert_eq!(p3.older, server_older);

        // 4. newer.is_none() after undo with total > min_rows trims only down to min_rows.
        let mut p4 = page(
            &["m0", "m1", "m2", "m3", "m4", "m5"],
            Some(json!({"kind":"before","messageID":"m0"})),
            None,
        );
        assert!(trim_restored_prefix(&mut p4, "m4", 4));
        assert_eq!(ids(&p4), ["m2", "m3", "m4", "m5"]);
        assert_eq!(p4.older, Some(json!({"kind":"before","messageID":"m2"})));

        // 5. first missing returns false and leaves the page untouched.
        let mut p5 = page(&["m0", "m1"], server_older.clone(), None);
        assert!(!trim_restored_prefix(&mut p5, "missing", 2));
        assert_eq!(ids(&p5), ["m0", "m1"]);
        assert_eq!(p5.older, server_older);

        // 6. min_rows == 0 matches public restore() and always drains ..index.
        let mut p6 = page(&["m0", "m1", "m2"], server_older.clone(), None);
        assert!(trim_restored_prefix(&mut p6, "m2", 0));
        assert_eq!(ids(&p6), ["m2"]);
        assert_eq!(p6.older, Some(json!({"kind":"before","messageID":"m2"})));

        // 7. keep_from == 0 with index > 0 and older == None keeps older == None.
        let mut p7 = page(&["m0", "m1", "m2"], None, None);
        assert!(trim_restored_prefix(&mut p7, "m2", 3));
        assert_eq!(ids(&p7), ["m0", "m1", "m2"]);
        assert_eq!(p7.older, None);

        // 8. index == 0 preserves older verbatim for both None and Some.
        let mut p8_none = page(&["m0", "m1"], None, None);
        assert!(trim_restored_prefix(&mut p8_none, "m0", 5));
        assert_eq!(ids(&p8_none), ["m0", "m1"]);
        assert_eq!(p8_none.older, None);

        let mut p8_some = page(&["m0", "m1"], server_older.clone(), None);
        assert!(trim_restored_prefix(&mut p8_some, "m0", 5));
        assert_eq!(ids(&p8_some), ["m0", "m1"]);
        assert_eq!(p8_some.older, server_older);
    }
}
