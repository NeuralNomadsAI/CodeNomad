use std::{cmp::Ordering, sync::LazyLock};

use serde_json::Value;

pub(super) fn tag(value: &Value) -> &str {
    value["tag_name"].as_str().filter(|s| !s.is_empty()).or(value["name"].as_str()).unwrap_or_default()
}

pub(super) fn version(tag: &str) -> &str {
    let tag = crate::shared::js_trim(tag);
    tag.strip_prefix("rune-v")
        .or_else(|| tag.strip_prefix("rune-V"))
        .or_else(|| tag.strip_prefix(['v', 'V']))
        .unwrap_or(tag)
}

pub(super) fn is_rune_stable_tag(tag: &str) -> bool {
    let trimmed = crate::shared::js_trim(tag);
    let has_prefix = trimmed.starts_with("rune-v")
        || trimmed.starts_with("rune-V")
        || trimmed.starts_with('v')
        || trimmed.starts_with('V');
    let ver = version(trimmed);
    has_prefix && !ver.is_empty() && !ver.contains('-') && ver.as_bytes()[0].is_ascii_digit()
}

pub(super) fn timestamp(release: &Value) -> i64 {
    release["published_at"]
        .as_str()
        .or(release["created_at"].as_str())
        .and_then(|date| date.parse::<jiff::Timestamp>().ok())
        .map_or(0, jiff::Timestamp::as_millisecond)
}

pub(super) fn listed(release: &Value) -> bool {
    release["draft"] != true && !version(tag(release)).is_empty()
}

pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parse(input: &str) -> ([i64; 3], Option<&str>) {
        let version = version(input);
        let (core, suffix) = version.split_once('-').map_or((version, None), |(core, suffix)| (core, Some(suffix)));
        let mut parts = core.split('.');
        let numbers = std::array::from_fn(|_| {
            let part = parts.next().unwrap_or_default().trim_start();
            let start = usize::from(part.starts_with(['+', '-']));
            let count = part.as_bytes()[start..].iter().take_while(|c| c.is_ascii_digit()).count();
            part[..start + count].parse().unwrap_or(0)
        });
        (numbers, suffix.filter(|s| !s.is_empty()))
    }
    let (a, a_suffix) = parse(a);
    let (b, b_suffix) = parse(b);
    a.cmp(&b).then_with(|| match (a_suffix, b_suffix) {
        (Some(a), Some(b)) => collation().compare(a, b),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => Ordering::Equal,
    })
}

fn collation() -> &'static icu_collator::CollatorBorrowed<'static> {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        let locale = sys_locale::get_locale().and_then(|locale| locale.parse::<icu_locale_core::Locale>().ok());
        icu_collator::Collator::try_new(locale.map(Into::into).unwrap_or_default(), Default::default()).unwrap_or_else(
            |_| {
                icu_collator::Collator::try_new(Default::default(), Default::default())
                    .expect("the compiled root collation is available")
            },
        )
    });
    &COLLATOR
}
