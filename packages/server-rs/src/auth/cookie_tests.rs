use axum::{
    Json,
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
};

use super::{DEFAULT_COOKIE, cookies, devices};

fn assert_invalid_cookie(result: Result<(Option<String>, Option<String>), crate::Error>) {
    let (status, Json(body)) = result.expect_err("expected 400 Invalid cookie");
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(body["error"], "Invalid cookie");
}

#[test]
fn unrelated_cookies_with_raw_percent_or_invalid_utf8_do_not_break_requests() {
    let mut headers = HeaderMap::new();
    headers.append(
        header::COOKIE,
        HeaderValue::from_str(&format!(
            "cf_clearance=100%; bad_pct=foo%ZZbar; bad_utf8=%FF%FE; trailing=abc%; {}=dev%2Btoken; {DEFAULT_COOKIE}=sess%2F1",
            devices::COOKIE
        ))
        .unwrap(),
    );

    let (session, device) = cookies(&headers, DEFAULT_COOKIE).expect("unrelated malformed cookies must be ignored");
    assert_eq!(session.as_deref(), Some("sess/1"));
    assert_eq!(device.as_deref(), Some("dev+token"));
}

#[test]
fn unrelated_only_malformed_cookies_yield_none_without_error() {
    let mut headers = HeaderMap::new();
    headers.append(
        header::COOKIE,
        HeaderValue::from_static("third_party=50%off; other=%C0%AF; duplicate=1; duplicate=2; bare_flag"),
    );

    let (session, device) = cookies(&headers, DEFAULT_COOKIE).expect("unrelated cookies must be ignored");
    assert_eq!(session, None);
    assert_eq!(device, None);
}

#[test]
fn malformed_codenomad_cookies_still_return_400_invalid_cookie() {
    for raw in [
        format!("{DEFAULT_COOKIE}=abc%2"),
        format!("{DEFAULT_COOKIE}=abc%ZZ"),
        format!("{DEFAULT_COOKIE}=%FF%FE"),
        format!("{}=dev%1", devices::COOKIE),
        format!("{}=dev%GG", devices::COOKIE),
        format!("{}=%80", devices::COOKIE),
        format!("good=1; {DEFAULT_COOKIE}=ok; {DEFAULT_COOKIE}=dup"),
        format!("{}=one; {}=two", devices::COOKIE, devices::COOKIE),
    ] {
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, HeaderValue::from_str(&raw).unwrap());
        assert_invalid_cookie(cookies(&headers, DEFAULT_COOKIE));
    }
}

#[test]
fn duplicate_codenomad_cookies_across_headers_return_400_invalid_cookie() {
    let mut headers = HeaderMap::new();
    headers.append(header::COOKIE, HeaderValue::from_str(&format!("{}=one", devices::COOKIE)).unwrap());
    headers.append(header::COOKIE, HeaderValue::from_str(&format!("{}=two", devices::COOKIE)).unwrap());
    assert_invalid_cookie(cookies(&headers, DEFAULT_COOKIE));
}

#[test]
fn non_utf8_cookie_header_still_returns_400_invalid_cookie() {
    let mut headers = HeaderMap::new();
    headers.append(header::COOKIE, HeaderValue::from_bytes(b"other=\xff; codenomad_session=ok").unwrap());
    assert_invalid_cookie(cookies(&headers, DEFAULT_COOKIE));
}
