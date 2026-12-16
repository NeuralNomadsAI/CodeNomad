use std::borrow::Cow;

pub(super) const CAPABILITY: &str = " TOKEN\n";
pub(super) const ACK_LIMIT: u64 = 516;

pub(super) fn usable_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= ACK_LIMIT as usize - "OK \n".len()
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

pub(super) fn acknowledgement(offer: &str, token: Option<&str>) -> Cow<'static, str> {
    if offer.ends_with(CAPABILITY)
        && let Some(token) = token.filter(|token| usable_token(token))
    {
        format!("OK {token}\n").into()
    } else {
        "OK\n".into()
    }
}

pub(super) fn parse_acknowledgement(ack: &str) -> Option<Option<&str>> {
    if ack == "OK\n" {
        return Some(None);
    }
    let token = ack.strip_prefix("OK ")?.strip_suffix('\n')?;
    usable_token(token).then_some(Some(token))
}

#[test]
fn private_focus_handshake_forwards_a_bounded_token_when_the_owner_can_read_it() {
    let old = "FOCUS 123\n";
    let current = format!("FOCUS 123{CAPABILITY}");
    let token = "xdg-token_1/abc";
    assert_eq!(acknowledgement(old, Some(token)), "OK\n");
    assert_eq!(parse_acknowledgement("OK\n"), Some(None));
    let ack = acknowledgement(&current, Some(token));
    assert_eq!(parse_acknowledgement(&ack), Some(Some(token)));
    let max = "x".repeat(512);
    assert_eq!(
        acknowledgement(&current, Some(&max)).len(),
        ACK_LIMIT as usize
    );
    for token in ["", "a b", "a\rb", "a\nb", &"x".repeat(513)] {
        assert_eq!(acknowledgement(&current, Some(token)), "OK\n");
        assert_eq!(parse_acknowledgement(&format!("OK {token}\n")), None);
    }
    assert_eq!(parse_acknowledgement("OK partial"), None);
}
