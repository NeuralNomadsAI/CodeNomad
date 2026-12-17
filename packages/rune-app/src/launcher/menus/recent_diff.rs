pub(super) type Rows = Vec<serde_json::Value>;

/// Recent projects kept in the server's history; the launcher filter finds older ones.
pub(super) const MAX_RECENT_FOLDERS: usize = 200;

pub(super) fn same_recent_path(left: &str, right: &str) -> bool {
    codenomad_client::same_server_path(left, right) || left == right
}

pub(super) fn merge_recent_folders_diff(
    expected: &[serde_json::Value],
    next_rows: &[serde_json::Value],
    mut current: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    fn row_path(row: &serde_json::Value) -> Option<&str> {
        row.get("path").and_then(serde_json::Value::as_str)
    }
    // 1. Propagate removals (present in expected, absent in next_rows).
    for old in expected {
        let Some(old_path) = row_path(old) else {
            continue;
        };
        let still_present = next_rows
            .iter()
            .any(|row| row_path(row).is_some_and(|p| same_recent_path(p, old_path)));
        if !still_present {
            current.retain(|row| !row_path(row).is_some_and(|p| same_recent_path(p, old_path)));
        }
    }
    // 2. Propagate projectName edits and newly added rows.
    let mut additions = Vec::new();
    for next in next_rows {
        let Some(next_path) = row_path(next) else {
            continue;
        };
        // A second spelling can have a different name and timestamp. Only an actual
        // reopen may put a deleted path back; a rename retains the original timestamp.
        if expected.contains(next) {
            continue;
        }
        let mut matches = expected
            .iter()
            .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)));
        let prev = matches
            .clone()
            .find(|row| {
                row_path(row) == Some(next_path) && row["lastAccessed"] == next["lastAccessed"]
            })
            .or_else(|| matches.next());
        match prev {
            Some(old) => {
                if next["lastAccessed"] != old["lastAccessed"]
                    && let Some(time) = next["lastAccessed"].as_u64()
                {
                    let mut found = false;
                    for target in current
                        .iter_mut()
                        .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                    {
                        found = true;
                        if time > target["lastAccessed"].as_u64().unwrap_or_default() {
                            target["lastAccessed"] = time.into();
                        }
                    }
                    if !found {
                        additions.push(next.clone());
                    }
                }
                if old.get("projectName") != next.get("projectName") {
                    for target in current
                        .iter_mut()
                        .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                    {
                        if let Some(obj) = target.as_object_mut() {
                            match next.get("projectName") {
                                Some(name) => {
                                    obj.insert("projectName".into(), name.clone());
                                }
                                None => {
                                    obj.remove("projectName");
                                }
                            }
                        }
                    }
                }
            }
            None => {
                let mut matched_current = false;
                for target in current
                    .iter_mut()
                    .filter(|row| row_path(row).is_some_and(|p| same_recent_path(p, next_path)))
                {
                    matched_current = true;
                    if let Some(obj) = target.as_object_mut() {
                        if let Some(name) = next.get("projectName").filter(|v| !v.is_null()) {
                            obj.insert("projectName".into(), name.clone());
                        }
                        if let Some(next_ts) =
                            next.get("lastAccessed").and_then(serde_json::Value::as_u64)
                            && obj
                                .get("lastAccessed")
                                .and_then(serde_json::Value::as_u64)
                                .is_none_or(|current_ts| next_ts > current_ts)
                        {
                            obj.insert("lastAccessed".into(), next_ts.into());
                        }
                    }
                }
                if !matched_current {
                    additions.push(next.clone());
                }
            }
        }
    }
    if !additions.is_empty() {
        current.splice(0..0, additions);
    }
    trim_recents(&mut current);
    current
}

pub(super) fn upsert_recent_row(
    mut rows: Vec<serde_json::Value>,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) -> Vec<serde_json::Value> {
    let existing = rows.iter().position(|row| {
        row.get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| same_recent_path(path, folder))
    });
    let mut row = existing
        .map(|index| rows.remove(index))
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    row["path"] = folder.into();
    row["lastAccessed"] = now_ms.into();
    if let Some(name) = custom_name.map(str::trim).filter(|name| !name.is_empty()) {
        row["projectName"] = name.into();
    }
    rows.insert(0, row);
    rows
}

pub(super) fn trim_recents(rows: &mut Rows) {
    if rows.len() > MAX_RECENT_FOLDERS {
        // Stored order may differ from access order: drop the least recently opened.
        rows.sort_by_key(|row| std::cmp::Reverse(row["lastAccessed"].as_u64().unwrap_or(0)));
        rows.drain(MAX_RECENT_FOLDERS..);
    }
}

pub(super) fn set_recent_name(rows: &mut Rows, folder: &str, trimmed: Option<&str>) -> bool {
    let mut updated = false;
    for row in rows {
        if row
            .get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| same_recent_path(path, folder))
            && let Some(obj) = row.as_object_mut()
        {
            match trimmed {
                Some(name) => {
                    let next = serde_json::Value::String(name.to_owned());
                    if obj.get("projectName") != Some(&next) {
                        obj.insert("projectName".into(), next);
                        updated = true;
                    }
                }
                None => {
                    if obj.remove("projectName").is_some() {
                        updated = true;
                    }
                }
            }
        }
    }
    updated
}
