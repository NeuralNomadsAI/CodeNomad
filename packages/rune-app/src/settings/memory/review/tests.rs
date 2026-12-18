use super::*;
use codenomad_client::settings::memory::{Kind, timestamp};

fn seeded_200_review() -> Review {
    let mut review = Review::default();
    let owner = ServerOwner::fixture();
    let baseline = timestamp("2026-06-01T00:00:00Z").unwrap();
    let scope_key = "global".to_owned();
    review.scope = Some(Scope::Global);
    review.expanded = true;
    review.key = Some(Key {
        owner: owner.clone(),
        scope: Scope::Global,
        context: None,
    });
    review
        .seen
        .seed_baseline(owner.seen_key(), &scope_key, baseline);
    let entries: Vec<Entry> = (0..200)
        .map(|i| Entry {
            id: format!("entry-{i:03}"),
            title: format!("Project memory entry {i:03}"),
            kind: match i % 3 {
                0 => Kind::Fact,
                1 => Kind::Preference,
                _ => Kind::Reference,
            },
            text: "Stored note body".into(),
            created: if i == 199 {
                "2026-06-04T12:00:00Z".into()
            } else {
                "2026-05-01T12:00:00Z".into()
            },
            updated: if i == 198 {
                "2026-06-03T12:00:00Z".into()
            } else {
                "2026-05-02T12:00:00Z".into()
            },
            revision: "a".repeat(64),
            flagged: i == 197,
        })
        .collect();
    review.set_snapshot(List {
        scope_key,
        observed_at: "2026-06-05T00:00:00Z".into(),
        cleanup_directory: Some("D:/CodeNomad".into()),
        cleanup_writable: true,
        entries,
    });
    review
}

#[test]
fn review_view_200_entries_badges_and_timing() {
    let review = seeded_200_review();
    let list = review.snapshot.as_ref().unwrap();
    let server = review.key.as_ref().unwrap().owner.seen_key();
    let baseline = review.seen.baseline(server, &list.scope_key);
    // Cached timestamps must match Seen::badge for every entry.
    for (index, entry) in list.entries.iter().enumerate() {
        let (created, updated) = review.entry_times[index];
        assert_eq!(
            super::super::seen::Seen::badge_for_times(baseline, created, updated),
            review.seen.badge(server, list, entry)
        );
    }
    assert_eq!(review.seen.badge(server, list, &list.entries[0]), None);
    assert_eq!(
        review.seen.badge(server, list, &list.entries[198]),
        Some("settings.memory.modified")
    );
    assert_eq!(
        review.seen.badge(server, list, &list.entries[199]),
        Some("settings.memory.new")
    );
    let t0 = std::time::Instant::now();
    crate::strings::with_locale("en", || {
        for _ in 0..100 {
            let mut layers = Vec::new();
            let _el = review.view::<()>(None, false, &mut layers, |_, _| {}, |_, _| {});
        }
    });
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!("RUNE_MEMORY_VIEW_BENCH 100x200_entries={ms:.2}ms");
}
