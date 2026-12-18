//! Byte-oriented RFC 8259 JSON object/array scanning without allocating intermediate `Value` trees.

pub(crate) fn parse_short_string(raw: &str, max_raw: usize) -> Option<String> {
    (raw.len() <= max_raw).then(|| serde_json::from_str::<String>(raw).ok()).flatten()
}

pub(crate) fn parse_string(raw: &str) -> Option<String> {
    serde_json::from_str::<String>(raw).ok()
}

/// Streams through a JSON object's top-level `"key": value` entries with zero intermediate
/// `BTreeMap` or `String` allocations. Only short keys (`<= 64` bytes, matching the target
/// field names) are decoded and forwarded to `visit`. Duplicate keys naturally follow last-wins
/// order matching JS `JSON.parse`.
pub(crate) fn for_each_json_object_field<'a>(raw: &'a str, visit: impl FnMut(&str, &'a str)) -> Option<()> {
    for_each_json_object_field_while(raw, || true, visit)
}

pub(crate) fn for_each_json_object_field_while<'a>(
    raw: &'a str,
    current: impl Fn() -> bool + Copy,
    mut visit: impl FnMut(&str, &'a str),
) -> Option<()> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'}') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        return (i == bytes.len()).then_some(());
    }
    loop {
        if !current() || bytes.get(i) != Some(&b'"') {
            return None;
        }
        let key_start = i;
        let key_end = skip_json_value(bytes, key_start, current)?;
        let key_tok = &raw[key_start..key_end];
        i = key_end;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val_start = i;
        let val_end = skip_json_value(bytes, val_start, current)?;
        let val_tok = &raw[val_start..val_end];
        if key_tok.len() <= 16 && !key_tok.as_bytes().contains(&b'\\') {
            visit(&key_tok[1..key_tok.len() - 1], val_tok);
        } else if key_tok.len() <= 256
            && let Some(decoded) = parse_string(key_tok)
        {
            visit(&decoded, val_tok);
        } else {
            // Surface oversized keys (>256 raw bytes, well above any schema key even when fully
            // `\uXXXX`-escaped) via a NUL sentinel so strict-schema validators reject them.
            visit("\0", val_tok);
        }
        i = val_end;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i) {
            Some(&b',') => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
            Some(&b'}') => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                return (i == bytes.len()).then_some(());
            }
            _ => return None,
        }
    }
}

/// Advances past a JSON string starting at the opening `b'"'` at `start`, returning the exclusive
/// end index right after the closing `b'"'`. Uses SIMD `memchr2` in 64 KiB chunks so cancellation
/// via `current()` remains responsive on multi-MiB strings.
fn skip_json_string(bytes: &[u8], start: usize, current: &impl Fn() -> bool) -> Option<usize> {
    let mut i = start + 1;
    let mut next_check = i.saturating_add(64 * 1024);
    while i < bytes.len() {
        if i >= next_check {
            if !current() {
                return None;
            }
            next_check = i.saturating_add(64 * 1024);
        }
        let end = bytes.len().min(next_check);
        let Some(rel) = memchr::memchr2(b'"', b'\\', &bytes[i..end]) else {
            i = end;
            continue;
        };
        i += rel;
        if bytes[i] == b'"' {
            return Some(i + 1);
        }
        i += 2;
    }
    None
}

/// Advances past one complete JSON value starting at `start` (string, object, array, number,
/// boolean, or null) and returns its exclusive end byte offset.
fn skip_json_value(bytes: &[u8], start: usize, current: impl Fn() -> bool) -> Option<usize> {
    let first = *bytes.get(start)?;
    match first {
        b'"' => skip_json_string(bytes, start, &current),
        b'{' | b'[' => {
            let mut i = start + 1;
            let mut depth = 1usize;
            let mut next_check = i.saturating_add(64 * 1024);
            while i < bytes.len() {
                if i >= next_check {
                    if !current() {
                        return None;
                    }
                    next_check = i.saturating_add(64 * 1024);
                }
                match bytes[i] {
                    b'"' => {
                        i = skip_json_string(bytes, i, &current)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            None
        }
        _ => {
            let mut i = start;
            while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                if i % (64 * 1024) == 0 && !current() {
                    return None;
                }
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

/// Streams through up to `limit` elements of a JSON array slice with zero intermediate `Vec`
/// allocations, calling `visit(index, element_slice)` for each element.
pub(crate) fn for_each_json_array_item<'a>(
    raw: &'a str,
    limit: usize,
    mut visit: impl FnMut(usize, &'a str),
) -> Option<()> {
    try_each_json_array_item(
        raw,
        limit,
        || true,
        |index, item| {
            visit(index, item);
            true
        },
    )
}

pub(crate) fn try_each_json_array_item<'a>(
    raw: &'a str,
    limit: usize,
    current: impl Fn() -> bool,
    mut visit: impl FnMut(usize, &'a str) -> bool,
) -> Option<()> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b']') {
        return Some(());
    }
    let mut count = 0usize;
    loop {
        if !current() {
            return None;
        }
        if count >= limit {
            return Some(());
        }
        let start = i;
        let mut depth = 0usize;
        let mut next_check = i.saturating_add(64 * 1024);
        while i < bytes.len() {
            if i >= next_check {
                if !current() {
                    return None;
                }
                next_check = i.saturating_add(64 * 1024);
            }
            match bytes[i] {
                b'"' => {
                    i = skip_json_string(bytes, i, &current)?;
                    continue;
                }
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth > 0 => depth -= 1,
                b',' | b']' if depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        if i >= bytes.len() || depth != 0 {
            return None;
        }
        let slice = raw[start..i].trim();
        if slice.is_empty() {
            return None;
        }
        if !visit(count, slice) {
            return None;
        }
        count += 1;
        if bytes[i] == b']' {
            return Some(());
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }
}
