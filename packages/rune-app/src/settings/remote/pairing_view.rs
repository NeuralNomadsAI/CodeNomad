use super::{Pairing, Preferences, Remote, qr};
use crate::strings::t;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    section_header::{self, HeaderScale},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub(super) struct Copy {
    #[cfg(target_arch = "wasm32")]
    reply: Option<(String, codenomad_client::Receiver<bool>)>,
    target: Option<String>,
    result: Option<bool>,
}

impl Copy {
    pub fn poll(&mut self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some((target, result)) = self
            .reply
            .as_ref()
            .and_then(|(target, reply)| reply.try_recv().ok().map(|ok| (target.clone(), ok)))
        {
            self.reply = None;
            self.target = Some(target);
            self.result = Some(result);
            return true;
        }
        false
    }

    pub fn copied(&self, url: &str) -> bool {
        self.result == Some(true) && self.target.as_deref() == Some(url)
    }

    pub fn failed(&self, url: &str) -> bool {
        self.result == Some(false) && self.target.as_deref() == Some(url)
    }

    pub fn write(&mut self, url: &str, _prefs: &Preferences, _tx: &mut rune::Tx) {
        crate::clipboard_epoch::note_clipboard_write();
        #[cfg(not(target_arch = "wasm32"))]
        {
            _tx.copy(url.to_owned());
            self.target = Some(url.to_owned());
            self.result = Some(true);
        }
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::JsCast;
            if self.reply.is_some() {
                return;
            }
            let Some(clipboard) = web_sys::window().and_then(|window| {
                js_sys::Reflect::get(window.navigator().as_ref(), &"clipboard".into())
                    .ok()?
                    .dyn_into::<web_sys::Clipboard>()
                    .ok()
            }) else {
                self.target = Some(url.to_owned());
                self.result = Some(false);
                return;
            };
            let result = clipboard.write_text(url);
            let (out, reply) = codenomad_client::bounded(1);
            self.reply = Some((url.to_owned(), reply));
            self.target = Some(url.to_owned());
            self.result = None;
            let wake = _prefs.main_wake.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let copied = wasm_bindgen_futures::JsFuture::from(result).await.is_ok();
                if out.try_send(copied).is_ok()
                    && let Some(wake) = wake
                {
                    wake();
                }
            });
        }
    }
}

pub(super) fn view<S: 'static>(
    pairing: &Pairing,
    copy: &Copy,
    busy: bool,
    shared: &Rc<RefCell<Preferences>>,
    access: fn(&mut S) -> Option<&mut Remote>,
) -> El {
    let shared = shared.clone();
    let label = t(if copy.copied(&pairing.url) {
        "remoteControl.pairing.copied"
    } else {
        "remoteControl.pairing.copy"
    });
    let expires = t("remoteControl.pairing.expires")
        .replace("{time}", &expiry_time(&pairing.expires_at_rfc3339));
    let qr_element = qr::encode(&pairing.url).map(|matrix| {
        chrome::qr::code(
            matrix.side,
            &matrix.modules,
            t("remoteControl.pairing.qrAlt"),
        )
    });
    col()
        .full_width()
        .separate(Space::Sm)
        .child(section_header::heading(
            t("remoteControl.pairing.title"),
            HeaderScale::Title,
        ))
        .child(
            text(t("remoteControl.pairing.description"))
                .text_role(TextRole::Small)
                .wrap(),
        )
        .children(qr_element)
        .child(
            rune_theme_codenomad::card::Card::inset()
                .no_gap()
                .child(
                    text(&pairing.url)
                        .full_width()
                        .text_role(TextRole::Mono)
                        .wrap_anywhere()
                        .literal_direction()
                        .selectable(true),
                )
                .build(),
        )
        .child(layout::action_row().child(chrome::secondary_action_tx(
            label,
            busy,
            move |s, tx| {
                let Some(state) = access(s) else {
                    return;
                };
                let prefs = shared.borrow();
                if let Some(active) = state.pairing.as_ref()
                    && prefs.can_retry()
                    && state.owner.as_ref()
                        == state
                            .active_backend(&prefs)
                            .map(|backend| &backend.client_id)
                    && !active.pairing.remaining().is_zero()
                {
                    let url = active.pairing.url.clone();
                    state.copy.write(&url, &prefs, tx);
                }
            },
        )))
        .child(text(&expires).text_role(TextRole::Small).wrap())
        .children(copy.failed(&pairing.url).then(|| {
            rune_theme_codenomad::feedback::inline_error(t("messageSection.quote.copyFailed"))
        }))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_rfc3339_millis(stamp: &str) -> Option<u64> {
    let s = stamp.trim();
    if !s.is_ascii() || s.len() < 20 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: u64 = s[11..13].parse().ok()?;
    let minute: u64 = s[14..16].parse().ok()?;
    let second: u64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = &s[19..];
    let mut millis: u64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let frac = &after_dot[..digits];
        let scaled = match frac.len() {
            1 => frac.parse::<u64>().ok()? * 100,
            2 => frac.parse::<u64>().ok()? * 10,
            _ => frac[..3].parse::<u64>().ok()?,
        };
        millis = scaled;
        rest = &after_dot[digits..];
    }
    let tz_offset_secs: i64 = if rest.eq_ignore_ascii_case("Z") {
        0
    } else if rest.len() == 6
        && matches!(rest.as_bytes()[0], b'+' | b'-')
        && rest.as_bytes()[3] == b':'
    {
        let sign = if rest.as_bytes()[0] == b'-' { -1 } else { 1 };
        let th: i64 = rest[1..3].parse().ok()?;
        let tm: i64 = rest[4..6].parse().ok()?;
        if th > 23 || tm > 59 {
            return None;
        }
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };
    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days * 86_400 + (hour * 3600 + minute * 60 + second) as i64 - tz_offset_secs;
    u64::try_from(secs)
        .ok()?
        .checked_mul(1000)?
        .checked_add(millis)
}

pub(super) fn last_seen(stamp: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use js_sys::{Date, Object};
        let date = Date::new(&stamp.into());
        if date.get_time().is_finite()
            && let Some(value) = date
                .to_locale_string(crate::strings::format_locale(), &Object::new())
                .as_string()
        {
            return value;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(millis) = parse_rfc3339_millis(stamp) {
        let zone = crate::settings::stats::dates::timezone();
        return crate::settings::stats::dates::date_time(
            millis,
            crate::strings::format_locale(),
            &zone,
        );
    }
    stamp.to_owned()
}

fn expiry_time(stamp: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use js_sys::{Date, Object};
        let date = Date::new(&stamp.into());
        if date.get_time().is_finite()
            && let Some(value) = date
                .to_locale_time_string(crate::strings::format_locale())
                .as_string()
        {
            let _ = Object::new();
            return value;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(millis) = parse_rfc3339_millis(stamp) {
        let zone = crate::settings::stats::dates::timezone();
        return crate::settings::stats::dates::date_time(
            millis,
            crate::strings::format_locale(),
            &zone,
        );
    }
    stamp.to_owned()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::parse_rfc3339_millis;

    #[test]
    fn parse_rfc3339_millis_handles_valid_stamps_and_rejects_non_ascii_without_panicking() {
        assert_eq!(parse_rfc3339_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_millis("2026-11-29T12:34:56.789Z"),
            Some(1_795_955_696_789)
        );
        assert_eq!(
            parse_rfc3339_millis("2026-11-29T13:34:56+01:00"),
            Some(1_795_955_696_000)
        );
        // Multi-byte UTF-8 at byte index 18 or anywhere must return None, never panic.
        assert_eq!(parse_rfc3339_millis("2026-11-29T12:34:5éZ"), None);
        assert_eq!(parse_rfc3339_millis("éééééééééééééééééééé"), None);
        assert_eq!(parse_rfc3339_millis("2026-11-29T12:34:56.1éZ"), None);
    }
}
