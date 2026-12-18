use super::super::super::{apply_patch, error, format, output, todo};
use super::super::{
    COPY_BUDGET, Children, MAX_COPY_BYTES, MAX_COPY_PAGES, ReportCopyKey, ToolCopyKey,
};
use crate::{State, backend::Backend, content::Part};
use codenomad_client::{Receiver, bounded, runtime};
use std::{sync::Arc, time::Duration};

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

impl Children {
    pub(in crate::chat::tools::children) fn fetch_report(
        s: &State,
        key: &ReportCopyKey,
        shared: Option<(Arc<codenomad_client::stream::ChildSettlement>, u64)>,
    ) -> Option<(codenomad_client::Sender<()>, Receiver<Option<String>>)> {
        let backend = s.transcript_display.children.backend.clone()?;
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        let (parent, row_id, part_index, child) = (
            key.parent.clone(),
            key.row_id.clone(),
            key.part_index,
            key.child.clone(),
        );
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        crate::platform::spawn(async move {
            crate::platform::reads::cancellable(&cancelled, async {
                let body = with_timeout(COPY_BUDGET, async {
                    let (_owned_rx, settlement, rev_before) = match shared {
                        Some((settlement, rev_before)) => (None, settlement, rev_before),
                        None => {
                            let (rx, settlement) = backend.watch_child(&parent)?;
                            let rev = settlement.revocation_gen();
                            (Some(rx), settlement, rev)
                        }
                    };
                    let _slot = reads.background(&cancelled).await?;
                    let page = backend.child_page(&parent).await.ok().flatten()?;
                    if settlement.revocation_gen() != rev_before {
                        return None;
                    }
                    page.rows
                        .iter()
                        .find(|row| row.id == row_id)
                        .and_then(|row| {
                            row.parts
                                .get(part_index)
                                .and_then(|part| match part {
                                    Part::SubagentReport(report) if report.child == child => {
                                        Some(report.body.clone())
                                    }
                                    _ => None,
                                })
                                .or_else(|| {
                                    row.parts.iter().rev().find_map(|part| match part {
                                        Part::SubagentReport(report) if report.child == child => {
                                            Some(report.body.clone())
                                        }
                                        _ => None,
                                    })
                                })
                        })
                })
                .await;
                if out.send(body).await.is_ok() {
                    wake();
                }
            })
            .await;
        });
        Some((cancel, rx))
    }

    pub(in crate::chat::tools::children) fn fetch_tool_section(
        s: &State,
        key: &ToolCopyKey,
        shared: Option<(Arc<codenomad_client::stream::ChildSettlement>, u64)>,
    ) -> Option<(codenomad_client::Sender<()>, Receiver<Option<String>>)> {
        let backend = s.transcript_display.children.backend.clone()?;
        let (out, rx) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        let key = key.clone();
        let wake = s.wake.clone();
        let reads = s.reads.clone();
        crate::platform::spawn(async move {
            crate::platform::reads::cancellable(&cancelled, async {
                let expected_parent = key.parent.as_deref().unwrap_or(&backend.session);
                let body = with_timeout(COPY_BUDGET, async {
                    let (_owned_rx, settlement, rev_before) = match shared {
                        Some((settlement, rev_before)) => (None, settlement, rev_before),
                        None => {
                            let (rx, settlement) = backend.watch_child(&key.child)?;
                            let rev = settlement.revocation_gen();
                            (Some(rx), settlement, rev)
                        }
                    };
                    let location = {
                        let _slot = reads.background(&cancelled).await?;
                        backend
                            .child_ownership_token(&key.child, expected_parent)
                            .await
                            .ok()??
                    };
                    let page = {
                        let _slot = reads.background(&cancelled).await?;
                        backend
                            .child_page_request(
                                &key.child,
                                serde_json::json!({"kind": "around", "messageID": key.row_id}),
                            )
                            .await
                            .ok()
                    };
                    let page = match page {
                        Some(page) => page,
                        None => {
                            let _slot = reads.background(&cancelled).await?;
                            backend
                                .child_page_under(&key.child, expected_parent)
                                .await
                                .ok()??
                        }
                    };
                    let still_owned = {
                        let _slot = reads.background(&cancelled).await?;
                        backend
                            .child_ownership_token(&key.child, expected_parent)
                            .await
                            .ok()?
                    };
                    if still_owned != Some(location) || settlement.revocation_gen() != rev_before {
                        return None;
                    }
                    let tool =
                        page.rows
                            .iter()
                            .find(|row| row.id == key.row_id)
                            .and_then(|row| {
                                row.parts.iter().find_map(|part| match part {
                                    Part::Tool(tool) if tool.id == key.call => Some(tool.as_ref()),
                                    _ => None,
                                })
                            })?;
                    match key.section {
                        0 => format::bounded_json(&tool.input, MAX_COPY_BYTES),
                        1 => {
                            if let Some(value) = format::structured_output(tool) {
                                match format::format_unknown(value, Some(MAX_COPY_BYTES)) {
                                    format::Formatted::Text(source, _) => Some(source),
                                    _ => None,
                                }
                            } else if tool.name == "todowrite" {
                                todo::copy(tool)
                            } else if apply_patch::handles(tool) {
                                apply_patch::copy_all(None, tool).or_else(|| {
                                    let mut parts = [""; 4];
                                    output(tool, &mut parts);
                                    let joined = parts.concat();
                                    (!joined.is_empty()).then_some(joined)
                                })
                            } else {
                                let mut parts = [""; 4];
                                output(tool, &mut parts);
                                Some(parts.concat())
                            }
                        }
                        _ => Some(error(tool).to_owned()),
                    }
                })
                .await;
                if out.send(body).await.is_ok() {
                    wake();
                }
            })
            .await;
        });
        Some((cancel, rx))
    }
}

pub(super) async fn with_timeout<T>(
    budget: Duration,
    fut: impl std::future::Future<Output = Option<T>>,
) -> Option<T> {
    use std::{future::Future, task::Poll};
    let mut fut = std::pin::pin!(fut);
    let mut timer = std::pin::pin!(runtime::sleep(budget));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = fut.as_mut().poll(cx) {
            return Poll::Ready(value);
        }
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

pub(super) async fn copy_child_steps_bounded(
    backend: &Backend,
    reads: &crate::platform::reads::Reads,
    cancelled: &Receiver<()>,
    child: &str,
    expected_parent: &str,
    settlement: &codenomad_client::stream::ChildSettlement,
    rev_before: u64,
) -> Option<String> {
    use std::{collections::HashSet, io};
    struct Limited(Vec<u8>, usize);
    impl io::Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0.len().saturating_add(bytes.len()) > self.1 {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let deadline = runtime::Instant::now() + COPY_BUDGET;
    let location = {
        let _slot = reads.background(cancelled).await?;
        backend
            .child_ownership_token(child, expected_parent)
            .await
            .ok()??
    };
    let mut out = Limited(Vec::new(), MAX_COPY_BYTES);
    io::Write::write_all(&mut out, b"[\n").ok()?;
    let mut count = 0usize;
    let mut seen_rows = HashSet::new();
    let mut cursor = Some(serde_json::json!({"kind": "oldest"}));
    let mut seen_cursors = HashSet::new();
    for _ in 0..MAX_COPY_PAGES {
        if runtime::Instant::now() >= deadline || settlement.revocation_gen() != rev_before {
            return None;
        }
        let Some(request) = cursor.take() else {
            break;
        };
        let encoded_cursor = request.to_string();
        if encoded_cursor.len() > 4096 {
            return None;
        }
        let cursor_key = (
            request["kind"].as_str().unwrap_or_default().to_owned(),
            request["messageID"].as_str().unwrap_or_default().to_owned(),
            fnv1a64(encoded_cursor.as_bytes()),
        );
        if !seen_cursors.insert(cursor_key) {
            return None;
        }
        let (rows, newer) = {
            let _slot = reads.background(cancelled).await?;
            backend.child_raw_tools_request(child, request).await.ok()?
        };
        if settlement.revocation_gen() != rev_before {
            return None;
        }
        for (row_id, tools) in rows {
            if !seen_rows.insert(row_id) {
                continue;
            }
            for part in tools {
                if count > 0 {
                    io::Write::write_all(&mut out, b",\n").ok()?;
                }
                serde_json::to_writer_pretty(&mut out, &part).ok()?;
                count += 1;
            }
        }
        cursor = newer;
    }
    if cursor.is_some()
        || runtime::Instant::now() >= deadline
        || settlement.revocation_gen() != rev_before
    {
        return None;
    }
    io::Write::write_all(&mut out, if count > 0 { b"\n]" } else { b"]" }).ok()?;
    let still_owned = {
        let _slot = reads.background(cancelled).await?;
        backend
            .child_ownership_token(child, expected_parent)
            .await
            .ok()?
    };
    (still_owned == Some(location) && settlement.revocation_gen() == rev_before)
        .then(|| String::from_utf8(out.0).ok())
        .flatten()
}
