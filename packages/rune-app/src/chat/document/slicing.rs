use super::STEP;
use std::borrow::Cow;

pub(super) fn units(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

pub(in crate::chat) fn exceeds_units(s: &str, limit: usize) -> bool {
    if s.len() <= limit {
        return false;
    }
    if s.len() > limit.saturating_mul(3) || s.is_ascii() {
        return true;
    }
    s.encode_utf16().nth(limit).is_some()
}

fn line_cut_floor(budget: usize) -> usize {
    // A preferred newline must be beyond the previous reveal's entire budget.
    budget - (budget / 10).min(STEP)
}

pub(super) fn ascii_line_cut(s: &str, budget: usize) -> usize {
    let limit = budget.min(s.len());
    if limit == s.len() {
        return limit;
    }
    let min = line_cut_floor(budget);
    s.as_bytes()[min..limit]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(limit, |rel| min + rel + 1)
}

pub(super) fn prefix_only(source: &str, budget: usize) -> &str {
    if source.len() <= budget {
        return source;
    }
    if source.is_ascii() {
        return &source[..ascii_line_cut(source, budget)];
    }
    let (bytes, _) = end(&[source], budget);
    &source[..bytes]
}

// Offsets match Solid's UTF-16 counts; Rust slicing always lands on UTF-8 boundaries.
pub(super) fn end(parts: &[&str], budget: usize) -> (usize, usize) {
    let mut bytes = 0;
    let mut count = 0;
    let mut line = None;
    let min = line_cut_floor(budget);
    for c in parts.iter().flat_map(|s| s.chars()) {
        let next = count + c.len_utf16();
        if next > budget {
            return line.unwrap_or((bytes, count));
        }
        count = next;
        bytes += c.len_utf8();
        if c == '\n' && count > min {
            line = Some((bytes, count));
        }
    }
    (bytes, count)
}

pub(super) fn end_pair(
    parts: &[&str],
    budget: usize,
    next_budget: usize,
) -> ((usize, usize), usize) {
    let min_first = line_cut_floor(budget);
    let min_next = line_cut_floor(next_budget);
    let mut bytes = 0;
    let mut count = 0;
    let mut first: Option<(usize, usize)> = None;
    let mut first_line = None;
    let mut next_line = None;
    for c in parts.iter().flat_map(|s| s.chars()) {
        let step = count + c.len_utf16();
        if first.is_none() && step > budget {
            first = Some(first_line.unwrap_or((bytes, count)));
        }
        if step > next_budget {
            return (
                first.unwrap_or_else(|| first_line.unwrap_or((bytes, count))),
                next_line.unwrap_or(count),
            );
        }
        count = step;
        bytes += c.len_utf8();
        if c == '\n' {
            if first.is_none() && count > min_first {
                first_line = Some((bytes, count));
            }
            if count > min_next {
                next_line = Some(count);
            }
        }
    }
    (first.unwrap_or((bytes, count)), count)
}

pub(super) fn prefix_measured<'a>(
    parts: &[&'a str],
    budget: usize,
    total: usize,
) -> (Cow<'a, str>, usize, usize, usize) {
    let next_budget = budget.saturating_add(STEP);
    let ((bytes, count), next) = if total <= budget {
        ((parts.iter().map(|s| s.len()).sum(), total), total)
    } else if let [one] = parts
        && one.is_ascii()
    {
        let cut = ascii_line_cut(one, budget);
        let next = if total <= next_budget {
            total
        } else {
            ascii_line_cut(one, next_budget)
        };
        ((cut, cut), next)
    } else if total <= next_budget {
        (end(parts, budget), total)
    } else {
        end_pair(parts, budget, next_budget)
    };
    let shown = match parts {
        [one] => Cow::Borrowed(&one[..bytes]),
        _ => {
            let mut left = bytes;
            let mut shown = String::with_capacity(bytes);
            for part in parts {
                let take = left.min(part.len());
                shown.push_str(&part[..take]);
                left -= take;
                if left == 0 {
                    break;
                }
            }
            Cow::Owned(shown)
        }
    };
    (shown, count, total - count, next - count)
}
