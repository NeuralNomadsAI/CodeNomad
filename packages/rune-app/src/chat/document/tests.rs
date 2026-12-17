use super::{
    PROSE_LIMIT, STEP, prefix_measured, prose_at,
    slicing::{ascii_line_cut, end, end_pair, prefix_only},
    units, window_with_total,
};
use crate::State;
use rune::{El, text};
use std::borrow::Cow;

fn prefix<'a>(parts: &[&'a str], budget: usize) -> (Cow<'a, str>, usize, usize, usize) {
    prefix_measured(parts, budget, parts.iter().map(|part| units(part)).sum())
}

#[test]
fn utf16_windows_keep_line_cuts_and_count_the_next_step() {
    let (shown, width, hidden, more) = prefix(&["$ ", "🦀", "\n", "abc"], 3);
    assert_eq!((&*shown, width, hidden, more), ("$ ", 2, 6, 6));
    let line = format!("{}\n{}", "a".repeat(94), "b".repeat(600_000));
    let (_, width, hidden, more) = prefix(&[&line], 100);
    assert_eq!((width, hidden, more), (95, 600_000, 250_005));
}

#[test]
fn markdown_diff_fence_exposes_copy_frame_and_square_code_blocks() {
    use rune::{Env, Runtime};
    const SOURCE: &str = "```diff\n-old\n+new\n```\n\n```rust\nlet x = 1;\n```\n";
    let s = crate::init();
    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                prose_at(s, "example".into(), SOURCE, false, PROSE_LIMIT)
            })
        },
        (800.0, 500.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.016);
    let (x, y) = rt
        .find("example-diff-0-copy")
        .expect("markdown diff fence must expose a copy button via Markdown::diff_frame");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(clipboard.text().unwrap().trim_end(), "-old\n+new");
}

#[test]
fn final_keyboard_reveal_focuses_content_even_when_unretained_tail_remains() {
    use rune::{Env, Key, Runtime};
    fn view(s: &State, _: &mut rune::Cx<State>) -> El {
        static SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let source = SOURCE.get_or_init(|| "a".repeat(20_000));
        crate::strings::with_locale("en", || {
            window_with_total(
                s,
                "partial".into(),
                &[source.as_str()],
                10_000,
                Some((source.len(), 100_000)),
                |shown, _| text(shown),
            )
        })
    }
    let s = crate::init();
    let mut rt = Runtime::new(s, view, (800.0, 500.0), Env::new(false, 1.0));
    rt.frame(0.016);
    assert!(rt.find("reveal-partial").is_some());
    rt.update(|_, tx| tx.focus("reveal-partial", true));
    rt.frame(0.016);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("reveal-partial")));
    rt.key(Key::Enter.into());
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(
        rt.find("reveal-partial").is_none(),
        "reveal button must disappear once all retained text is shown"
    );
    rt.update(|_, tx| {
        assert_eq!(
            tx.focused(),
            Some("partial-content"),
            "keyboard focus must move to content_key on final retained reveal even when unretained units remain"
        );
    });
}

#[test]
fn fast_prefix_paths_match_reference_end_for_ascii_non_ascii_and_multipart() {
    // ASCII single part with newline inside [min, budget) and inside [min_next, next_budget)
    let ascii = format!(
        "{}\n{}\n{}\n{}",
        "a".repeat(94),
        "b".repeat(250_000),
        "c".repeat(10),
        "d".repeat(50_000)
    );
    let budget = 100;
    let next_budget = budget + STEP;
    assert_eq!(ascii_line_cut(&ascii, budget), end(&[&ascii], budget).0);
    assert_eq!(
        ascii_line_cut(&ascii, next_budget),
        end(&[&ascii], next_budget).0
    );
    assert_eq!(
        prefix_only(&ascii, budget),
        &ascii[..end(&[&ascii], budget).0]
    );
    let (shown, count, hidden, more) = prefix(&[&ascii], budget);
    let ref_first = end(&[&ascii], budget);
    let ref_next = end(&[&ascii], next_budget);
    assert_eq!(shown.as_ref(), &ascii[..ref_first.0]);
    assert_eq!(count, ref_first.1);
    assert_eq!(hidden, units(&ascii) - ref_first.1);
    assert_eq!(more, ref_next.1 - ref_first.1);

    // Non-ASCII where UTF-8 byte length > budget but UTF-16 unit length <= budget, with a newline > min.
    let cjk = format!("{}\n{}", "漢".repeat(92), "字".repeat(5));
    assert!(cjk.len() > budget && units(&cjk) <= budget);
    assert_eq!(prefix_only(&cjk, budget), cjk.as_str());

    // Non-ASCII multi-part exceeding next_budget: end_pair must match two independent end() calls.
    let p1 = format!("{}🦀\n{}", "é".repeat(91), "x".repeat(120_000));
    let p2 = format!("{}🦀\n{}", "y".repeat(129_950), "z".repeat(40_000));
    let parts = [p1.as_str(), p2.as_str()];
    let (pair_first, pair_next) = end_pair(&parts, budget, next_budget);
    assert_eq!(pair_first, end(&parts, budget));
    assert_eq!(pair_next, end(&parts, next_budget).1);
}
