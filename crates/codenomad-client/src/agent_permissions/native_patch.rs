//! Native permission patch projection, shared by Rune and the Rust relay.
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

pub fn json_string(value: &RawValue) -> Option<serde_json::Result<Cow<'_, str>>> {
    let raw = value.get();
    raw.starts_with('"').then(|| {
        if raw.contains('\\') {
            serde_json::from_str::<String>(raw).map(Cow::Owned)
        } else {
            Ok(Cow::Borrowed(&raw[1..raw.len() - 1]))
        }
    })
}

pub fn nonempty(text: &str) -> bool {
    text.chars()
        .any(|c| c != '\u{feff}' && (!c.is_whitespace() || c == '\u{0085}'))
}

#[derive(Deserialize)]
struct FilePatch<'a> {
    #[serde(borrow)]
    file: Option<&'a RawValue>,
    #[serde(borrow)]
    patch: Option<&'a RawValue>,
}

pub fn files_patch(
    files: &RawValue,
) -> serde_json::Result<Option<(Cow<'_, str>, Option<Cow<'_, str>>)>> {
    if !files.get().starts_with('[') {
        return Ok(None);
    }
    let rows = serde_json::from_str::<Vec<&RawValue>>(files.get())?;
    let mut patches = Vec::new();
    for row in rows {
        if !row.get().starts_with('{') {
            continue;
        }
        let file: FilePatch<'_> = serde_json::from_str(row.get())?;
        if let Some(text) = file
            .patch
            .and_then(json_string)
            .transpose()?
            .filter(|text| nonempty(text))
        {
            let path = file.file.and_then(json_string).transpose()?;
            patches.push((text, path));
        }
    }
    if patches.len() < 2 {
        return Ok(patches.pop());
    }
    let mut combined = String::new();
    for (text, path) in patches {
        if let Some(path) = path {
            combined.push_str("Index: ");
            combined.push_str(&serde_json::to_string(path.as_ref())?);
            combined.push('\n');
        }
        combined.push_str(&text);
        combined.push('\n');
    }
    Ok(Some((Cow::Owned(combined), None)))
}
