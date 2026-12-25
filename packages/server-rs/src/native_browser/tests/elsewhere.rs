use super::super::*;
use super::target;

fn window(client: Uuid, computer: &str, watched_ago: Option<u64>, opened_ago: Option<u64>) -> Target {
    let page = opened_ago.map(|ago| json!({"url":"http://localhost:3000/","title":"Shop","openedAgo":ago}));
    let mut body = target("workspace", "ses_shared");
    body.report =
        serde_json::from_value(json!({"client":client,"computer":computer,"watchedAgo":watched_ago,"page":page}))
            .unwrap();
    body
}

#[test]
fn the_latest_opened_preview_is_offered_to_the_other_computer_and_closes_the_older_one() {
    let holds = Holds::default();
    let (office, tablet) = (Uuid::new_v4(), Uuid::new_v4());
    let (desk, desk_twin, lap) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let put = |id, body| holds.registry.lock().unwrap().put(id, body, Instant::now(), true).unwrap();
    let seen = |id| holds.elsewhere(id).map(|other| json!(other));

    put(desk, window(office, "OFFICE", None, Some(5_000)));
    put(desk_twin, window(office, "OFFICE", None, None));
    put(lap, window(tablet, "TABLET", None, None));
    assert_eq!(seen(lap), Some(json!({"computer":"OFFICE","url":"http://localhost:3000/","title":"Shop"})));
    // The application's own windows settle between themselves.
    assert_eq!((seen(desk), seen(desk_twin)), (None, None));

    put(lap, window(tablet, "TABLET", None, Some(0)));
    assert_eq!(seen(lap), None);
    assert_eq!(seen(desk).unwrap()["computer"], "TABLET");
    // A renewal that still carries the older preview does not take the conversation back.
    put(desk, window(office, "OFFICE", None, Some(6_000)));
    assert_eq!((seen(lap), seen(desk).is_some()), (None, true));

    holds.release(lap);
    assert_eq!(seen(desk), None);
}

#[test]
fn a_new_page_opens_where_the_conversation_is_watched_else_on_this_computer() {
    let holds = Holds::default();
    let (desk, lap) = (Uuid::new_v4(), Uuid::new_v4());
    let first = || holds.windows("ses_shared", &["workspace".to_owned()]).0[0].id;
    let put = |id, local, watched_ago| {
        let mut body = window(id, "computer", watched_ago, None);
        body.local = local;
        holds.registry.lock().unwrap().put(id, body, Instant::now(), true).unwrap();
    };
    put(desk, true, None);
    put(lap, false, None);
    assert_eq!(first(), desk);
    put(lap, false, Some(1_000));
    assert_eq!(first(), lap);
    put(desk, true, Some(0));
    assert_eq!(first(), desk);
    // Left open an hour ago, a screen is not being watched.
    put(desk, true, None);
    put(lap, false, Some(3_600_000));
    assert_eq!(first(), desk);
}

#[tokio::test]
async fn a_waiting_window_hears_at_once_that_a_page_opened_elsewhere() {
    let holds = Holds::default();
    let (desk, lap) = (Uuid::new_v4(), Uuid::new_v4());
    let put = |id, opened| {
        holds.registry.lock().unwrap().put(id, window(id, "computer", None, opened), Instant::now(), true).unwrap()
    };
    put(lap, None);
    let waiting = holds.channel(lap).unwrap();
    let (heard, ()) = tokio::join!(waiting.next(), async {
        put(desk, Some(0));
    });
    assert_eq!(heard, Some(json!({"renew":true})));
}
