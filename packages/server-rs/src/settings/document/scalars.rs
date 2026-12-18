/// Quotes unquoted YAML 1.1 binary integer scalars (`[+-]?0b[01]+`) in plain-scalar positions and
/// escapes literal YAML 1.1 Unicode line breaks (U+0085, U+2028, U+2029) inside double-quoted
/// scalars so `serde_norway` matches the TypeScript YAML 1.2 core schema parser.
pub(super) fn quote_yaml11_binary_scalars(text: &str) -> std::borrow::Cow<'_, str> {
    normalize_scalars(text, false)
}

pub(super) const BINARY_TAGS: &[&str] = &["!!binary", "!<tag:yaml.org,2002:binary>"];
pub(super) const MIGRATING_BINARY_TAG: &str = "codenomad-migration-binary";
pub(super) const MIGRATING_INTEGER_TAG: &str = "codenomad-migration-integer";

fn tag_directives(text: &str) -> std::collections::BTreeMap<&str, &str> {
    let mut handles = std::collections::BTreeMap::from([("!!", "tag:yaml.org,2002:"), ("!", "!")]);
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.starts_with('%') {
            let mut fields = line.split_ascii_whitespace();
            if let (Some("%TAG"), Some(handle), Some(prefix)) = (fields.next(), fields.next(), fields.next()) {
                handles.insert(handle, prefix);
            }
        } else if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            break;
        }
    }
    handles
}

fn migration_tag<'a>(property: &'a str, handles: &std::collections::BTreeMap<&str, &str>) -> &'a str {
    let (prefix, suffix) = if let Some(tag) = property.strip_prefix("!<").and_then(|tag| tag.strip_suffix('>')) {
        ("", tag)
    } else if let Some(tag) = property.strip_prefix('!') {
        let end = tag.find('!').map_or(1, |n| n + 2);
        let Some(prefix) = handles.get(&property[..end]) else { return property };
        (*prefix, &property[end..])
    } else {
        return property;
    };
    let Ok(prefix) = percent_encoding::percent_decode_str(prefix).decode_utf8() else { return property };
    let Ok(suffix) = percent_encoding::percent_decode_str(suffix).decode_utf8() else { return property };
    let resolves_to = |tag: &str| tag.strip_prefix(prefix.as_ref()) == Some(suffix.as_ref());
    if resolves_to("tag:yaml.org,2002:binary") {
        "!<!codenomad-migration-binary>"
    } else if resolves_to("tag:yaml.org,2002:int") {
        "!<!codenomad-migration-integer>"
    } else if resolves_to("tag:yaml.org,2002:str") {
        "!<tag:yaml.org,2002:str>"
    } else {
        property
    }
}

pub(super) fn normalize_scalars(text: &str, migrating: bool) -> std::borrow::Cow<'_, str> {
    if !text.as_bytes().windows(2).any(|w| w == b"0b" || w == b"0B")
        && !text.contains(['\u{0085}', '\u{2028}', '\u{2029}'])
        && !(migrating && text.contains('!'))
    {
        return std::borrow::Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let handles = migrating.then(|| tag_directives(text));
    let mut out = String::with_capacity(text.len() + 16);
    let mut i = 0;
    let mut line_start = true;
    let mut line_indent = 0usize;
    let mut flow_depth = 0usize;
    let mut block_indent: Option<usize> = None;
    let mut plain_scalar_indent: Option<usize> = None;
    let mut pending_value_indent: Option<usize> = None;
    let mut can_start_scalar = true;
    while i < bytes.len() {
        if line_start {
            let start = i;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            let indent = i - start;
            let mut ws = i;
            while ws < bytes.len() && matches!(bytes[ws], b' ' | b'\t') {
                ws += 1;
            }
            let is_blank = ws >= bytes.len() || matches!(bytes[ws], b'\n' | b'\r');
            if let Some(bi) = block_indent {
                if is_blank || indent > bi {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    out.push_str(&text[start..i]);
                    continue;
                }
                block_indent = None;
            }
            line_indent = indent;
            out.push_str(&text[start..i]);
            line_start = false;
            if flow_depth == 0 {
                if let Some(pi) = plain_scalar_indent {
                    if is_blank || (indent > pi && bytes[i] != b'#') {
                        can_start_scalar = false;
                    } else {
                        plain_scalar_indent = None;
                        can_start_scalar = true;
                    }
                } else {
                    can_start_scalar = true;
                }
                if !is_blank && pending_value_indent.is_some_and(|pvi| indent <= pvi) {
                    pending_value_indent = None;
                }
            }
            if i >= bytes.len() {
                break;
            }
        }
        let b = bytes[i];
        if b == b'\n' {
            out.push('\n');
            i += 1;
            line_start = true;
            continue;
        }
        if b == b'\r' {
            out.push('\r');
            i += 1;
            continue;
        }
        if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r')) {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&text[start..i]);
            continue;
        }
        if let Some(handles) = &handles
            && can_start_scalar
            && matches!(b, b'!' | b'&')
        {
            let rest = &text[i..];
            let end = match rest.strip_prefix("!<").and_then(|tag| tag.find('>')) {
                Some(n) => i + n + 3,
                None => bytes[i..]
                    .iter()
                    .position(|byte| byte.is_ascii_whitespace() || b",[]{}".contains(byte))
                    .map_or(bytes.len(), |n| i + n),
            };
            let property = &text[i..end];
            // A local tag lets serde expose the binary type for block and escaped scalars too.
            out.push_str(migration_tag(property, handles));
            i = end;
            continue;
        }
        if can_start_scalar && b == b'"' {
            out.push('"');
            i += 1;
            let mut seg_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == 0xC2 && bytes.get(i + 1) == Some(&0x85) {
                    out.push_str(&text[seg_start..i]);
                    out.push_str("\\u0085");
                    i += 2;
                    seg_start = i;
                    continue;
                }
                if bytes[i] == 0xE2 && bytes.get(i + 1) == Some(&0x80) && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9))
                {
                    out.push_str(&text[seg_start..i]);
                    out.push_str(if bytes[i + 2] == 0xA8 { "\\u2028" } else { "\\u2029" });
                    i += 3;
                    seg_start = i;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    line_start = true;
                }
                i += 1;
            }
            out.push_str(&text[seg_start..i]);
            plain_scalar_indent = None;
            pending_value_indent = None;
            can_start_scalar = false;
            continue;
        }
        if can_start_scalar && b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    line_start = true;
                }
                i += 1;
            }
            out.push_str(&text[start..i]);
            plain_scalar_indent = None;
            pending_value_indent = None;
            can_start_scalar = false;
            continue;
        }
        if flow_depth == 0 && can_start_scalar && (b == b'|' || b == b'>') {
            let start = i;
            let mut j = i + 1;
            while j < bytes.len() && matches!(bytes[j], b'+' | b'-' | b'1'..=b'9') {
                j += 1;
            }
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j >= bytes.len() || matches!(bytes[j], b'\n' | b'\r' | b'#') {
                while j < bytes.len() && bytes[j] != b'\n' {
                    j += 1;
                }
                if j < bytes.len() {
                    j += 1;
                    line_start = true;
                }
                out.push_str(&text[start..j]);
                i = j;
                block_indent = Some(pending_value_indent.take().unwrap_or(line_indent));
                plain_scalar_indent = None;
                continue;
            }
        }
        if can_start_scalar {
            let mut j = i;
            if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
                j += 1;
            }
            if j + 2 < bytes.len() && bytes[j] == b'0' && (bytes[j + 1] == b'b' || bytes[j + 1] == b'B') {
                let mut k = j + 2;
                while k < bytes.len() && (bytes[k] == b'0' || bytes[k] == b'1') {
                    k += 1;
                }
                if k > j + 2 {
                    let mut after = k;
                    while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
                        after += 1;
                    }
                    let is_key_colon = bytes.get(k) == Some(&b':')
                        && bytes.get(k + 1).is_none_or(|c| {
                            matches!(c, b' ' | b'\t' | b'\r' | b'\n')
                                || (flow_depth > 0 && matches!(c, b',' | b']' | b'}'))
                        });
                    let should_quote = if flow_depth > 0 {
                        let mut f = after;
                        loop {
                            while f < bytes.len() && matches!(bytes[f], b' ' | b'\t' | b'\r' | b'\n') {
                                f += 1;
                            }
                            if f < bytes.len()
                                && bytes[f] == b'#'
                                && (f == 0 || matches!(bytes[f - 1], b' ' | b'\t' | b'\r' | b'\n'))
                            {
                                while f < bytes.len() && bytes[f] != b'\n' {
                                    f += 1;
                                }
                                continue;
                            }
                            break;
                        }
                        let is_flow_end = f >= bytes.len()
                            || matches!(bytes[f], b',' | b']' | b'}')
                            || (bytes[f] == b':'
                                && bytes
                                    .get(f + 1)
                                    .is_none_or(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}')));
                        is_key_colon || is_flow_end
                    } else {
                        let is_line_end = after >= bytes.len()
                            || matches!(bytes[after], b'\r' | b'\n')
                            || (bytes[after] == b'#' && after > k);
                        let mut continues_next_line = false;
                        if !is_key_colon && after < bytes.len() && matches!(bytes[after], b'\r' | b'\n') {
                            let mut nl = after;
                            loop {
                                while nl < bytes.len() && matches!(bytes[nl], b'\r' | b'\n') {
                                    nl += 1;
                                }
                                let mut next_indent = 0;
                                while nl + next_indent < bytes.len() && bytes[nl + next_indent] == b' ' {
                                    next_indent += 1;
                                }
                                let mut ws = nl + next_indent;
                                while ws < bytes.len() && matches!(bytes[ws], b' ' | b'\t') {
                                    ws += 1;
                                }
                                if ws < bytes.len() && matches!(bytes[ws], b'\r' | b'\n') {
                                    nl = ws;
                                    continue;
                                }
                                let parent_indent = pending_value_indent.unwrap_or(line_indent);
                                if next_indent > parent_indent && bytes.get(ws).is_some_and(|c| *c != b'#') {
                                    continues_next_line = true;
                                }
                                break;
                            }
                        }
                        (is_key_colon || is_line_end) && !continues_next_line
                    };
                    if should_quote {
                        out.push('"');
                        out.push_str(&text[i..k]);
                        out.push('"');
                        i = k;
                        plain_scalar_indent = None;
                        pending_value_indent = None;
                        can_start_scalar = false;
                        continue;
                    }
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
        match ch {
            '[' | '{' if can_start_scalar || flow_depth > 0 => {
                flow_depth += 1;
                plain_scalar_indent = None;
                pending_value_indent = None;
                can_start_scalar = true;
            }
            ']' | '}' if flow_depth > 0 => {
                flow_depth -= 1;
                can_start_scalar = false;
            }
            ',' => {
                can_start_scalar = flow_depth > 0;
            }
            ':' => {
                if bytes.get(i).is_none_or(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
                    || (migrating && flow_depth > 0 && i >= 2 && matches!(bytes[i - 2], b'\'' | b'"'))
                {
                    can_start_scalar = true;
                    plain_scalar_indent = None;
                    if flow_depth == 0 {
                        pending_value_indent = Some(line_indent);
                    }
                } else {
                    if flow_depth == 0 && can_start_scalar {
                        plain_scalar_indent = Some(pending_value_indent.take().unwrap_or(line_indent));
                    }
                    can_start_scalar = false;
                }
            }
            '-' | '?' if can_start_scalar => {
                if bytes.get(i).is_none_or(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) {
                    can_start_scalar = true;
                    plain_scalar_indent = None;
                    if flow_depth == 0 {
                        pending_value_indent = Some(line_indent);
                    }
                } else {
                    if flow_depth == 0 {
                        plain_scalar_indent = Some(pending_value_indent.take().unwrap_or(line_indent));
                    }
                    can_start_scalar = false;
                }
            }
            ' ' | '\t' => {}
            _ => {
                if flow_depth == 0 && can_start_scalar {
                    plain_scalar_indent = Some(pending_value_indent.take().unwrap_or(line_indent));
                }
                can_start_scalar = false;
            }
        }
    }
    std::borrow::Cow::Owned(out)
}
