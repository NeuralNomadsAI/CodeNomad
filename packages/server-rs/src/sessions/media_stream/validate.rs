//! Bounded JSON structural validators for `reference-v1` user message file lists.
pub(crate) use crate::shared::json_bounds::{json_bounds_within_while, json_node_count_within};
use crate::shared::json_scan::{for_each_json_array_item, for_each_json_object_field, parse_short_string};

/// Zero-allocation validator for `reference-v1` user message `files` arrays (matching
/// `user_files::reference`): avoids allocating a `serde_json::Value` tree even when a file entry
/// carries a multi-megabyte `name`, while strictly checking every key and value type.
pub(crate) fn valid_reference_files(raw: &str, max_count: usize) -> bool {
    let mut count = 0usize;
    let mut ok = true;
    for_each_json_array_item(raw, max_count + 1, |_idx, item| {
        if !ok {
            return;
        }
        count += 1;
        if count > max_count || !item.trim_start().starts_with('{') {
            ok = false;
            return;
        }
        let (mut has_mime, mut has_source) = (false, false);
        if for_each_json_object_field(item, |k, v| {
            if !ok {
                return;
            }
            let vt = v.trim();
            match k {
                "name" => {
                    if !vt.starts_with('"') {
                        ok = false;
                    }
                }
                "mime" => {
                    // Match TS `user-file-reference.ts:24-31`: any JSON string (including `""`).
                    if !vt.starts_with('"') {
                        ok = false;
                    } else {
                        has_mime = true;
                    }
                }
                "source" => {
                    if !vt.starts_with('{') {
                        ok = false;
                        return;
                    }
                    let (mut has_type, mut has_sha, mut kind, mut sha) = (false, false, None, None);
                    if for_each_json_object_field(vt, |sk, sv| {
                        let svt = sv.trim();
                        match sk {
                            "type" => {
                                has_type = true;
                                kind = parse_short_string(svt, 128);
                            }
                            "sha256" => {
                                has_sha = true;
                                sha = parse_short_string(svt, 512);
                            }
                            _ => ok = false,
                        }
                    })
                    .is_none()
                    {
                        ok = false;
                        return;
                    }
                    let source_ok = match kind.as_deref() {
                        Some("unavailable") => has_type && !has_sha,
                        Some("deferred") => {
                            has_type && has_sha && sha.as_deref().is_some_and(crate::sessions::user_files::valid_digest)
                        }
                        _ => false,
                    };
                    if source_ok {
                        has_source = true;
                    } else {
                        ok = false;
                    }
                }
                _ => ok = false,
            }
        })
        .is_none()
            || !has_mime
            || !has_source
        {
            ok = false;
        }
    })
    .is_some()
        && ok
}
