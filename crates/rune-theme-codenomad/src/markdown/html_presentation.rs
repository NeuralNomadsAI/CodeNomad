use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, ops::Range};

const MAX_DEPTH: usize = 16;
const MAX_TAG_BYTES: usize = 4_096;
const MAX_TABLE_CELLS: usize = 4_096;
// Keep every cell when the generated Markdown goes through Kit.
const KIT_TABLE_COLUMNS: usize = 128;
const MAX_FRAGMENT_BYTES: usize = 64 * 1024;

struct TagToken<'a> {
    name: &'a str,
    close: bool,
    empty: bool,
    end: usize,
}

fn token(text: &str) -> Option<TagToken<'_>> {
    let tail = text.strip_prefix('<')?;
    let name_start = 1 + usize::from(tail.starts_with('/'));
    let name_len = text[name_start..]
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':'))
        .count();
    let name = &text[name_start..name_start + name_len];
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let rest = &text[name_start + name_len..];
    if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>') {
        return None;
    }
    let mut quote = None;
    for (i, b) in rest.bytes().take(MAX_TAG_BYTES).enumerate() {
        match (quote, b) {
            (Some(q), b) if q == b => quote = None,
            (None, b'\'' | b'"') => quote = Some(b),
            (None, b'<') => return None,
            (None, b'>') => {
                let attrs = rest[..i].trim();
                let close = name_start == 2;
                return (!close || attrs.is_empty()).then_some(TagToken {
                    name,
                    close,
                    empty: attrs.ends_with('/'),
                    end: name_start + name_len + i + 1,
                });
            }
            _ => {}
        }
    }
    None
}

fn code_span(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let ticks = "`".repeat(text.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1);
    if text.trim_matches(' ').is_empty() {
        format!("{ticks}{text}{ticks}")
    } else {
        format!("{ticks} {text} {ticks}")
    }
}

fn script(text: &str, superscript: bool) -> String {
    let (plain, raised) = if superscript {
        ("0123456789+-=()in", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁱⁿ")
    } else {
        (
            "0123456789+-=()aeioxhklmnpst",
            "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑᵢₒₓₕₖₗₘₙₚₛₜ",
        )
    };
    if let Some(script) = text
        .chars()
        .map(|c| plain.find(c).and_then(|i| raised.chars().nth(i)))
        .collect::<Option<String>>()
    {
        return script;
    }
    let mut out = String::new();
    inline_literal(&mut out, text);
    format!("*{out}*")
}

// Inline HTML text must not introduce Markdown links, images, delimiters, or table separators.
// Entity escapes preserve those characters even beside Markdown punctuation.
fn inline_literal(out: &mut String, text: &str) {
    for (i, part) in text.split('&').enumerate() {
        if i > 0 {
            // Let CommonMark decode entities exactly once.
            if let Some((entity, rest)) = part.split_once(';').filter(|(name, _)| {
                !name.is_empty()
                    && name.len() <= 32
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
            }) {
                out.push('&');
                out.push_str(entity);
                out.push(';');
                super::push_escaped_markdown(out, rest);
                continue;
            }
            out.push_str("&#38;");
        }
        super::push_escaped_markdown(out, part);
    }
}

pub(super) fn push_literal(out: &mut String, text: &str) {
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        if body.contains("://") || body.contains("www.") {
            // Kit's empty-destination image fallback renders plain, non-autolinked text.
            super::push_escaped_image_fallback(out, body);
        } else {
            super::push_escaped_markdown(out, body);
        }
        if body.len() != line.len() {
            out.push_str("  \n");
        }
    }
}

fn decode_entities(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut encoded = String::from("a");
    inline_literal(&mut encoded, text);
    encoded.push('a');
    let mut decoded = String::new();
    for event in Parser::new(&encoded) {
        if let Event::Text(text) = event {
            decoded.push_str(&text);
        }
    }
    decoded
        .strip_prefix('a')
        .and_then(|s| s.strip_suffix('a'))
        .map_or(Cow::Borrowed(text), |decoded| {
            Cow::Owned(decoded.to_owned())
        })
}

fn replace_newlines(text: &str) -> Cow<'_, str> {
    if text.contains(['\r', '\n']) {
        Cow::Owned(text.replace(['\r', '\n'], " "))
    } else {
        Cow::Borrowed(text)
    }
}

#[derive(Clone, Copy)]
enum InlineKind {
    Code,
    Sub,
    Sup,
    Wrap(&'static str),
}

fn inline(
    text: &str,
    at: &mut usize,
    tag: TagToken<'_>,
    depth: usize,
    table: bool,
) -> Option<String> {
    if tag.close || depth == MAX_DEPTH {
        return None;
    }
    *at += tag.end;
    if tag.name.eq_ignore_ascii_case("br") {
        // Unicode's line separator wraps inside a GFM table cell too.
        return Some("&#8232;".into());
    }
    let kind = if tag.name.eq_ignore_ascii_case("b") || tag.name.eq_ignore_ascii_case("strong") {
        InlineKind::Wrap("**")
    } else if tag.name.eq_ignore_ascii_case("i") || tag.name.eq_ignore_ascii_case("em") {
        InlineKind::Wrap("*")
    } else if tag.name.eq_ignore_ascii_case("s") || tag.name.eq_ignore_ascii_case("del") {
        InlineKind::Wrap("~~")
    } else if tag.name.eq_ignore_ascii_case("kbd") || tag.name.eq_ignore_ascii_case("code") {
        InlineKind::Code
    } else if tag.name.eq_ignore_ascii_case("sub") {
        InlineKind::Sub
    } else if tag.name.eq_ignore_ascii_case("sup") {
        InlineKind::Sup
    } else {
        return None;
    };
    if tag.empty {
        return None;
    }
    let start = *at;
    let mut out = String::new();
    let mut nested = false;
    loop {
        let tail = &text[*at..];
        let next = tail.find('<')?;
        inline_literal(&mut out, &replace_newlines(&tail[..next]));
        *at += next;
        let child = token(&text[*at..])?;
        if child.close {
            let end = *at;
            *at += child.end;
            if !child.name.eq_ignore_ascii_case(tag.name) {
                return None;
            }
            return Some(match kind {
                InlineKind::Code if !nested => {
                    let raw = replace_newlines(&text[start..end]);
                    let decoded = decode_entities(&raw);
                    let code = code_span(&replace_newlines(&decoded));
                    if table && code.contains('|') {
                        code.replace('|', "\\|")
                    } else {
                        code
                    }
                }
                InlineKind::Sub | InlineKind::Sup if !nested => {
                    let raw = replace_newlines(&text[start..end]);
                    let decoded = decode_entities(&raw);
                    script(&replace_newlines(&decoded), matches!(kind, InlineKind::Sup))
                }
                InlineKind::Code | InlineKind::Sub | InlineKind::Sup => out,
                InlineKind::Wrap(marker) => {
                    let content = out.trim();
                    if content.is_empty() {
                        out
                    } else {
                        let before = out.len() - out.trim_start().len();
                        let after = before + content.len();
                        format!(
                            "{}{marker}{content}{marker}{}",
                            &out[..before],
                            &out[after..]
                        )
                    }
                }
            });
        }
        nested = true;
        out.push_str(&inline(text, at, child, depth + 1, table)?);
    }
}

fn structural_tag<'a>(text: &'a str, at: &mut usize) -> Option<TagToken<'a>> {
    *at += text[*at..].len() - text[*at..].trim_start().len();
    let tag = token(&text[*at..]).filter(|t| !t.empty)?;
    *at += tag.end;
    Some(tag)
}

fn table(text: &str, at: &mut usize) -> Option<String> {
    let mut section: Option<&str> = None;
    let mut rows = Vec::new();
    let mut cells = 0;
    let mut header = false;
    loop {
        let tag = structural_tag(text, at)?;
        if tag.close && section.is_none() && tag.name.eq_ignore_ascii_case("table") {
            break;
        } else if !tag.close
            && section.is_none()
            && (tag.name.eq_ignore_ascii_case("thead") || tag.name.eq_ignore_ascii_case("tbody"))
        {
            section = Some(tag.name);
        } else if tag.close
            && (tag.name.eq_ignore_ascii_case("thead") || tag.name.eq_ignore_ascii_case("tbody"))
            && section.is_some_and(|s| s.eq_ignore_ascii_case(tag.name))
        {
            section = None;
        } else if !tag.close && tag.name.eq_ignore_ascii_case("tr") {
            let mut row = Vec::new();
            loop {
                let cell = structural_tag(text, at)?;
                if cell.close && cell.name.eq_ignore_ascii_case("tr") {
                    break;
                }
                let is_header = cell.name.eq_ignore_ascii_case("th");
                if cell.close
                    || (!is_header && !cell.name.eq_ignore_ascii_case("td"))
                    || cells == MAX_TABLE_CELLS
                    || row.len() == KIT_TABLE_COLUMNS
                {
                    return None;
                }
                cells += 1;
                header |= rows.is_empty() && is_header;
                *at -= cell.end;
                row.push(cell_contents(text, at, cell.name)?);
            }
            if row.is_empty()
                || rows
                    .first()
                    .is_some_and(|first: &Vec<String>| first.len() != row.len())
            {
                return None;
            }
            rows.push(row);
        } else {
            return None;
        }
    }
    let columns = rows.first()?.len();
    let mut out = String::from("\n\n");
    let separator = format!("|{}\n", " --- |".repeat(columns));
    if !header {
        out.push('|');
        out.push_str(&" |".repeat(columns));
        out.push('\n');
        out.push_str(&separator);
    }
    for (i, row) in rows.iter().enumerate() {
        out.push_str(&format!("| {} |\n", row.join(" | ")));
        if i == 0 && header {
            out.push_str(&separator);
        }
    }
    out.push('\n');
    Some(out)
}

fn cell_contents(text: &str, at: &mut usize, name: &str) -> Option<String> {
    *at += token(&text[*at..])?.end;
    let mut out = String::new();
    loop {
        let tail = &text[*at..];
        let next = tail.find('<')?;
        inline_literal(&mut out, &replace_newlines(&tail[..next]));
        *at += next;
        let child = token(&text[*at..])?;
        if child.close {
            *at += child.end;
            return child.name.eq_ignore_ascii_case(name).then_some(out);
        }
        out.push_str(&inline(text, at, child, 0, true)?);
    }
}

fn replacement(text: &str, at: &mut usize, block: bool) -> Option<String> {
    let tag = token(text)?;
    if block && !tag.close && !tag.empty && tag.name.eq_ignore_ascii_case("table") {
        *at = tag.end;
        table(text, at)
    } else {
        inline(text, at, tag, 0, false)
    }
}

pub(super) fn rewrite(source: &str, options: Options, keep_dangerous: bool) -> Cow<'_, str> {
    if !source.contains('<') {
        return Cow::Borrowed(source);
    }
    let mut containers = Vec::new();
    let mut candidates: Vec<(bool, Range<usize>, usize)> = Vec::new();
    let mut image_depth = 0usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => image_depth = image_depth.saturating_sub(1),
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::TableCell | Tag::Item) => {
                containers.push(range.end);
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell | TagEnd::Item,
            ) => {
                containers.pop();
            }
            Event::Start(Tag::HtmlBlock) => {
                let end = range.end;
                candidates.push((true, range, end));
            }
            Event::InlineHtml(_) if image_depth == 0 => candidates.push((
                false,
                range,
                containers.last().copied().unwrap_or(source.len()),
            )),
            _ => {}
        }
    }
    let mut out = String::new();
    let mut written = 0;
    let mut skipped = 0;
    for (block, range, container_end) in candidates {
        if range.start < skipped {
            continue;
        }
        let container_end = container_end.max(range.end);
        let end = source.floor_char_boundary(container_end.min(range.start + MAX_FRAGMENT_BYTES));
        let mut start = range.start;
        skipped = range.end;
        loop {
            let Some(fragment) = source.get(start..end) else {
                break;
            };
            if !keep_dangerous
                && token(fragment).is_some_and(|tag| {
                    !tag.close
                        && ["script", "style", "iframe", "object", "embed"]
                            .iter()
                            .any(|name| tag.name.eq_ignore_ascii_case(name))
                })
                && let Some(used) = literal_end(&source[start..container_end])
            {
                // A file preview suppresses active HTML; transcript prose keeps it literal.
                out.push_str(&source[written..start]);
                written = start + used;
                skipped = skipped.max(written);
                break;
            }
            let mut used = 0;
            if let Some(rendered) = replacement(fragment, &mut used, block) {
                out.push_str(&source[written..start]);
                out.push_str(&rendered);
                written = start + used;
                skipped = skipped.max(written);
                if block {
                    start = written
                        + (source[written..end].len() - source[written..end].trim_start().len());
                    if start != end {
                        continue;
                    }
                }
            } else if !block {
                // Escape the entire rejected inline fragment, including Markdown in its body.
                // The conversion budget never limits how much rejected input is kept literal.
                let literal = &source[start..container_end];
                let tag_len = range.end - start;
                let literal_end = if token(literal).is_some() {
                    literal_end(literal).unwrap_or(literal.len()).max(tag_len)
                } else {
                    tag_len
                };
                out.push_str(&source[written..start]);
                push_literal(&mut out, &literal[..literal_end]);
                written = start + literal_end;
                skipped = skipped.max(written);
            } else if start != range.start {
                // A recognised sibling can end the Markdown HTML block. Keep its tail literal.
                out.push_str(&source[written..start]);
                push_literal(&mut out, &source[start..container_end]);
                written = container_end;
            }
            break;
        }
    }
    if written == 0 {
        Cow::Borrowed(source)
    } else {
        out.push_str(&source[written..]);
        Cow::Owned(out)
    }
}

fn literal_end(fragment: &str) -> Option<usize> {
    let open = token(fragment)?;
    if open.close || open.empty {
        return Some(open.end);
    };
    if ["img", "input", "hr", "embed", "wbr"]
        .iter()
        .any(|name| open.name.eq_ignore_ascii_case(name))
    {
        return Some(open.end);
    }
    let raw_text = ["script", "style", "iframe"]
        .iter()
        .any(|name| open.name.eq_ignore_ascii_case(name));
    let mut depth = 1;
    let mut at = open.end;
    while let Some(next) = fragment[at..].find('<') {
        at += next;
        if raw_text && !fragment[at..].starts_with("</") {
            at += 1;
            continue;
        }
        if let Some(tag) = token(&fragment[at..]) {
            at += tag.end;
            if tag.name.eq_ignore_ascii_case(open.name) && !tag.empty {
                if tag.close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at);
                    }
                } else {
                    depth += 1;
                }
            }
        } else {
            at += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests;
