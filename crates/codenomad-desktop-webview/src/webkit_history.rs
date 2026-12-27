//! Each traversal compares native objects against its three starting items.
//! IDs are slots in this fixed snapshot, independent of later list positions.
pub(crate) struct History<T> {
    captured: [Option<T>; 3],
}

// Registering this script with the view's user content controller keeps the
// named world alive between evaluations and installs listeners before page code.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
pub(crate) const SCRIPT: &str = include_str!("webkit_history.js");

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
pub(crate) fn with_witness(
    mut position: serde_json::Value,
    callback: crate::SnapshotCallback,
) -> (String, crate::SnapshotCallback) {
    let receive = move |result: Result<String, crate::WebViewError>| {
        position["webkit"] = result
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        callback(Ok(position.to_string()));
    };
    (SCRIPT.into(), Box::new(receive))
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            captured: [None, None, None],
        }
    }
}

impl<T> History<T> {
    // Toolbar back/forward can skip script-created entries without a user gesture.
    // Automation requests the captured item itself, including on those lists.
    pub(crate) fn destination(
        &self,
        forward: bool,
        item: impl Fn(i32) -> Option<T>,
        same: impl Fn(&T, &T) -> bool,
    ) -> Option<T> {
        // The isolated-world read is asynchronous. Recheck both objects before issuing.
        let offset = if forward { 1 } else { -1 };
        let target = item(offset)?;
        let expected = self.captured[if forward { 2 } else { 0 }].as_ref()?;
        (same(self.captured[1].as_ref()?, &item(0)?) && same(expected, &target)).then_some(target)
    }

    pub(crate) fn snapshot(
        &mut self,
        capture: bool,
        items: [Option<T>; 3],
        same: impl Fn(&T, &T) -> bool,
        url: impl FnOnce(&T) -> Option<String>,
    ) -> serde_json::Value {
        let origin = if capture { &items } else { &self.captured };
        let [back, current, forward] = items.each_ref().map(|slot| {
            let item = slot.as_ref()?;
            origin
                .iter()
                .position(|old| old.as_ref().is_some_and(|old| same(old, item)))
        });
        let snapshot = serde_json::json!({
            "back": back, "current": current, "forward": forward,
            "url": items[1].as_ref().and_then(url),
            "canGoBack": items[0].is_some(), "canGoForward": items[2].is_some(),
        });
        if capture {
            self.captured = items;
        }
        snapshot
    }
}

#[test]
fn webkit_history_follows_retained_items_across_traversal_and_branching() {
    let mut list = History::default();
    let mut read = |capture, items| {
        list.snapshot(capture, items, PartialEq::eq, |_| {
            Some("https://same.test/".into())
        })
    };
    let third = read(true, [Some('B'), Some('C'), Some('D')]);
    read(false, [Some('C'), Some('D'), None]);
    let second = read(false, [Some('A'), Some('B'), Some('C')]);
    assert_eq!(second["current"], third["back"]);
    assert_eq!(second["forward"], third["current"]);
    assert_eq!(
        read(false, [Some('B'), Some('C'), Some('D')])["current"],
        third["current"]
    );
    let branch = read(false, [Some('C'), Some('E'), None]);
    assert_ne!(branch["current"], third["forward"]);
    assert_eq!(branch["back"], third["current"]);
}

#[test]
fn webkit_history_keeps_the_reverse_id_after_a_url_rewrite() {
    let mut list = History::default();
    list.snapshot(true, [Some('B'), Some('C'), None], PartialEq::eq, |_| {
        Some("https://same.test/".into())
    });
    let snapshot = list.snapshot(false, [None, Some('B'), Some('C')], PartialEq::eq, |_| {
        Some("https://same.test/#section".into())
    });
    assert_eq!(snapshot["forward"], 1);
    assert_eq!(snapshot["url"], "https://same.test/#section");
}

#[test]
fn webkit_automation_targets_script_entries_instead_of_skipping_them() {
    let mut list = History::default();
    list.snapshot(
        true,
        [Some("B#1"), Some("B#2"), None],
        PartialEq::eq,
        |_| None,
    );
    let at = |i| ["B#1", "B#2"].get((i + 1) as usize).copied();
    assert_eq!(list.destination(false, at, PartialEq::eq), Some("B#1"));
    assert_eq!(list.destination(true, at, PartialEq::eq), None);
    assert_eq!(
        list.destination(false, |_| Some("B#2"), PartialEq::eq),
        None
    );
    list.snapshot(true, [None, Some("A"), Some("B")], PartialEq::eq, |_| None);
    let at = |i| ["A", "B"].get(i as usize).copied();
    assert_eq!(list.destination(true, at, PartialEq::eq), Some("B"));
    assert_eq!(list.destination(false, at, PartialEq::eq), None);
}
