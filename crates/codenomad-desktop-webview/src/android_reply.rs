//! What the Android `WebViewHost` sends back. Tests compile it on every platform.
use crate::WebViewError;
use serde_json::Value;

/// A history entry: its position in the native list and its address. Android hands out a copy of
/// the list, so entries have no identity of their own.
pub(crate) type Entry = (i64, String);

/// `evaluateJavascript` reports a script's value as JSON: the reader's string arrives quoted, and
/// `null` stands for a script that failed.
pub(crate) fn script_string(raw: &str) -> Result<String, WebViewError> {
    serde_json::from_str(raw).map_err(|_| WebViewError::RuntimeInitFailed)
}

/// The back, current and forward entries of `{"index","back","current","forward"}`.
pub(crate) fn history_entries(raw: &str) -> Option<[Option<Entry>; 3]> {
    let list: Value = serde_json::from_str(raw).ok()?;
    let index = list["index"].as_i64()?;
    list["current"].as_str()?;
    Some(
        [("back", -1), ("current", 0), ("forward", 1)].map(|(key, offset)| {
            list[key]
                .as_str()
                .map(|url| (index + offset, url.to_owned()))
        }),
    )
}

/// A `popstate` handler may rewrite the address of the entry it arrives on.
pub(crate) fn same_position(a: &Entry, b: &Entry) -> bool {
    a.0 == b.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webkit_history::History;

    #[test]
    fn script_results_keep_quotes_and_emoji_and_refuse_failures() {
        assert_eq!(
            script_string(r#""{\"name\":\"\\\"Send\\\" 🚀 \uD83D\uDE00\"}""#).as_deref(),
            Ok(r#"{"name":"\"Send\" 🚀 😀"}"#)
        );
        for failed in ["null", "", "{}", "42"] {
            assert_eq!(script_string(failed), Err(WebViewError::RuntimeInitFailed));
        }
    }

    #[test]
    fn history_positions_confirm_a_rewritten_entry_and_issue_only_from_the_captured_one() {
        let entries = |raw: &str| history_entries(raw).unwrap();
        let start =
            entries(r#"{"index":1,"back":"https:\/\/a.test\/","current":"https://b.test/"}"#);
        let mut history = History::default();
        let mut read = |capture, items| {
            history.snapshot(capture, items, same_position, |entry: &Entry| {
                Some(entry.1.clone())
            })
        };
        let before = read(true, start.clone());
        let after = read(
            false,
            entries(r##"{"index":0,"current":"https://a.test/#x","forward":"https://b.test/"}"##),
        );
        assert_eq!(after["current"], before["back"]);
        assert_eq!(after["forward"], before["current"]);
        assert_eq!(after["url"], "https://a.test/#x");

        let at = |items: &[Option<Entry>; 3], offset: i32| items[(offset + 1) as usize].clone();
        let target = history.destination(false, |offset| at(&start, offset), PartialEq::eq);
        assert_eq!(target, start[0]);
        let moved = entries(r#"{"index":1,"back":"https://a.test/","current":"https://c.test/"}"#);
        let target = history.destination(false, |offset| at(&moved, offset), PartialEq::eq);
        assert_eq!(target, None);
        assert_eq!(history_entries(r#"{"index":-1}"#), None);
    }
}
