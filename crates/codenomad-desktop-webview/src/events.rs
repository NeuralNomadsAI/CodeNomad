//! Bounded per-kind coalescing queue for native `WebViewEvent` notifications.
use crate::WebViewEvent;
use std::collections::VecDeque;

/// Preserve initialization, document invalidation, completion, URL and history
/// independently: a burst of one kind must not erase the last of another.
pub(crate) fn queue_event(events: &mut VecDeque<WebViewEvent>, event: WebViewEvent) {
    if events.len() >= 128 {
        use std::mem::discriminant;
        let stale = events.iter().enumerate().position(|(i, queued)| {
            // Two starts tell the bridge that another navigation superseded its request,
            // even when both loaded the same URL.
            let is_start = matches!(queued, WebViewEvent::NavigationStarting(_));
            matches!(
                queued,
                WebViewEvent::NavigationBlocked | WebViewEvent::NewWindowRequested(_)
            ) || events
                .range(i + 1..)
                .chain([&event])
                .filter(|newer| discriminant(queued) == discriminant(*newer))
                .nth(usize::from(is_start))
                .is_some()
        });
        events.remove(stale.expect("more events than event kinds"));
    }
    events.push_back(event);
}

#[cfg(test)]
mod tests {
    use super::queue_event;
    use crate::WebViewEvent;
    use std::collections::VecDeque;

    #[test]
    fn history_burst_preserves_evidence_of_a_superseded_navigation() {
        use WebViewEvent::*;
        let mut events = VecDeque::new();
        for path in ["a", "b"] {
            queue_event(
                &mut events,
                NavigationStarting(format!("https://example.test/{path}")),
            );
        }
        queue_event(
            &mut events,
            NavigationCompleted {
                success: true,
                can_go_back: true,
                can_go_forward: false,
            },
        );
        for _ in 0..256 {
            queue_event(
                &mut events,
                HistoryChanged {
                    can_go_back: true,
                    can_go_forward: false,
                },
            );
        }
        assert!(events.len() <= 128);
        assert_eq!(
            events[0],
            NavigationStarting("https://example.test/a".into())
        );
        assert_eq!(
            events[1],
            NavigationStarting("https://example.test/b".into())
        );
        assert!(matches!(
            events[2],
            NavigationCompleted { success: true, .. }
        ));
    }

    #[test]
    fn navigation_survives_a_burst_before_poll() {
        use WebViewEvent::*;
        let mut events = VecDeque::new();
        let start = NavigationStarting("https://example.test/".into());
        let completed = NavigationCompleted {
            success: true,
            can_go_back: false,
            can_go_forward: false,
        };
        let history = HistoryChanged {
            can_go_back: true,
            can_go_forward: false,
        };
        for event in [Ready, start.clone(), completed.clone(), history.clone()] {
            queue_event(&mut events, event);
        }
        for i in 0..256 {
            queue_event(
                &mut events,
                SourceChanged(format!("https://example.test/{i}")),
            );
        }
        for _ in 0..256 {
            queue_event(&mut events, history.clone());
        }
        assert!(events.len() <= 128);
        assert_eq!(events[0], Ready);
        assert_eq!(events[1], start);
        assert_eq!(events[2], completed);
        assert_eq!(events[3], SourceChanged("https://example.test/255".into()));
        assert_eq!(events.back(), Some(&history));
    }

    #[test]
    fn startup_survives_a_burst_of_history_events() {
        let mut events = VecDeque::new();
        queue_event(&mut events, WebViewEvent::Ready);
        for i in 0..256 {
            queue_event(
                &mut events,
                WebViewEvent::SourceChanged(format!("https://example.test/{i}")),
            );
        }
        assert_eq!(events.len(), 128);
        assert!(matches!(events.front(), Some(WebViewEvent::Ready)));
        assert!(
            matches!(events.back(), Some(WebViewEvent::SourceChanged(url)) if url.ends_with("/255"))
        );
    }
}
