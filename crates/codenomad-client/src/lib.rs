//! CodeNomad's bounded HTTP/SSE client and native session contracts.
//!
//! The application owns rendering, editors and environment/profile selection. This
//! crate owns the consumed API data, scoped requests and authoritative recovery.
#![forbid(unsafe_code)]

pub mod agent_api;
mod agent_permissions;
pub mod agents;
pub mod attachments;
pub mod automations;
pub mod backend;
pub mod background_shells;
pub mod blank_session_cleanup;
pub mod btw;
pub mod catalog;
pub mod content;
pub mod context_usage;
pub mod device_approval;
pub mod direct;
pub mod discord;
pub mod files;
pub mod folders;
pub mod git;
pub mod git_ops;
pub mod history;
pub mod http;
pub mod inbox;
pub mod interruption_receipts;
pub mod live_voice;
pub mod message_actions;
pub mod missions;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_browser;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_developer;
pub mod pairing;
pub mod panel_scripts;
pub mod permission_mode;
pub mod plugins;
pub mod previews;
pub mod prompt;
#[cfg(target_arch = "wasm32")]
mod prompt_browser;
pub mod prompt_catalogue;
mod prompt_command;
pub mod prompt_history;
mod prompt_receipt;
pub mod prompt_recovery;
pub mod prompt_shell;
pub mod provider_usage;
pub mod push;
pub mod recovery;
pub mod runtime;
pub mod search;
mod server_path;
pub mod session_actions;
pub mod session_cleanup;
pub mod session_goal;
pub mod session_instructions;
pub mod session_jobs;
pub mod session_transfer;
pub mod settings;
pub mod sidecars;
pub mod slack;
pub mod speech;
pub use server_path::absolute as absolute_server_path;
pub use server_path::basename as server_path_basename;
pub use server_path::file_uri as server_file_uri;
pub use server_path::{comparison_key as server_path_comparison_key, same as same_server_path};
pub mod stream;
pub mod telegram;
pub mod temporary_workspaces;
pub mod timeline;
pub mod transport;
pub mod wire;
pub mod workspaces_clone;
pub mod worktrees;
pub use async_channel::{Receiver, Sender, TryRecvError, bounded};

/// Notify an owner's event loop after publishing data, without depending on its UI framework.
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Returns whether `text` fits within `max` UTF-16 code units without scanning
/// short strings (`len <= max`) or obvious overflows (`len > 3 * max`).
pub fn within_utf16_units(text: &str, max: usize) -> bool {
    text.len() <= max
        || (text.len() <= max.saturating_mul(3) && text.encode_utf16().nth(max).is_none())
}

/// Case-insensitive ordering matching `a.to_lowercase().cmp(&b.to_lowercase())`,
/// without heap allocation when both inputs are ASCII.
pub fn cmp_lowercase(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        a.bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
    } else {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

/// Case-insensitive equality matching `a.to_lowercase() == b.to_lowercase()`,
/// without heap allocation when both inputs are ASCII.
pub fn eq_lowercase(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

/// Returns whether `haystack.to_lowercase().contains(needle_lower)`,
/// without heap allocation when both inputs are ASCII.
pub fn contains_lowercased(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        haystack.as_bytes().windows(needle.len()).any(|window| {
            window
                .iter()
                .zip(needle)
                .all(|(&h, &n)| h.to_ascii_lowercase() == n)
        })
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub completed: bool,
    pub body: String,
    pub usage: Option<content::Usage>,
    pub parts: Vec<content::Part>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod catalog_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod files_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod files_write_tests;
#[cfg(test)]
mod folders_tests;
#[cfg(test)]
mod fragment_tests;
#[cfg(test)]
mod history_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod inbox_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod prompt_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod prompt_transport_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod streaming_perf_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod transport_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod workspaces_clone_tests;

#[cfg(test)]
mod utf16_tests {
    use super::within_utf16_units;

    #[test]
    fn within_utf16_units_matches_full_count_across_utf8_widths() {
        assert!(within_utf16_units("", 0));
        for sample in ["a", "é", "€", "😀"] {
            assert!(!within_utf16_units(sample, 0));
        }

        assert!(within_utf16_units("abc", 4));
        assert!(within_utf16_units("abcd", 4));
        assert!(!within_utf16_units("abcde", 4));

        let two_byte_fit = "é".repeat(4);
        let two_byte_over = "é".repeat(5);
        assert!(within_utf16_units(&two_byte_fit, 4));
        assert!(!within_utf16_units(&two_byte_over, 4));

        let three_byte_fit = "€".repeat(4);
        let three_byte_over = "€".repeat(5);
        assert_eq!(three_byte_fit.len(), 12);
        assert!(within_utf16_units(&three_byte_fit, 4));
        assert!(!within_utf16_units(&three_byte_over, 4));

        assert!(within_utf16_units("😀😀", 4));
        assert!(!within_utf16_units("😀😀a", 4));
        assert_eq!("😀😀😀".len(), 12);
        assert!(!within_utf16_units("😀😀😀", 4));

        assert!(within_utf16_units("hello", usize::MAX));

        for sample in [
            "",
            "a",
            "é",
            "€",
            "😀",
            "aé€😀",
            "hello world",
            "éééééé",
            "€€€€€€",
            "😀😀😀😀",
            "a😀€é😀b€",
            "0123456789abcdef",
        ] {
            let expected_units = sample.encode_utf16().count();
            for max in 0..=12 {
                assert_eq!(
                    within_utf16_units(sample, max),
                    expected_units <= max,
                    "sample={sample:?} max={max} units={expected_units}"
                );
            }
        }
    }
}

#[cfg(test)]
mod case_tests {
    use super::{cmp_lowercase, contains_lowercased, eq_lowercase};

    #[test]
    fn matches_std_to_lowercase_order_and_equality() {
        let samples = [
            "",
            "abc",
            "ABC",
            "AbC",
            "abd",
            "ab",
            "a_b",
            "A-B",
            "k",
            "\u{212a}",
            "Éclair",
            "éclair",
            "ΟΔΥΣΣΕΥΣ",
            "οδυσσευς",
            "İ",
            "i\u{307}",
            "ß",
        ];
        for &a in &samples {
            for &b in &samples {
                assert_eq!(
                    cmp_lowercase(a, b),
                    a.to_lowercase().cmp(&b.to_lowercase()),
                    "cmp a={a:?} b={b:?}"
                );
                assert_eq!(
                    eq_lowercase(a, b),
                    a.to_lowercase() == b.to_lowercase(),
                    "eq a={a:?} b={b:?}"
                );
                assert_eq!(
                    contains_lowercased(a, b),
                    a.to_lowercase().contains(b),
                    "contains a={a:?} b={b:?}"
                );
            }
        }
    }
}
