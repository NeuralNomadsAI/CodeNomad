use rune_theme_codenomad::shell::notices::DateGroup;

pub(super) fn now_epoch_ms() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as i64)
    }
}

pub(super) fn classify_and_format(created_at_ms: i64, now_ms: i64) -> (DateGroup, String) {
    let Some(today) = local_civil(now_ms) else {
        return (DateGroup::Today, String::new());
    };
    let Some(item) = local_civil(created_at_ms) else {
        return (DateGroup::Today, String::new());
    };
    classify_civil(item, (today.0, today.1, today.2))
}

pub(super) fn classify_civil(
    item: (i32, i32, i32, i32, i32),
    today: (i32, i32, i32),
) -> (DateGroup, String) {
    let (iy, im, id, ih, imin) = item;
    let group = if (iy, im, id) == today {
        DateGroup::Today
    } else if (iy, im, id) == previous_day(today.0, today.1, today.2) {
        DateGroup::Yesterday
    } else {
        DateGroup::Earlier
    };
    (group, format!("{ih:02}:{imin:02}"))
}

pub(super) fn previous_day(year: i32, month: i32, day: i32) -> (i32, i32, i32) {
    if day > 1 {
        return (year, month, day - 1);
    }
    let (prev_year, prev_month) = if month > 1 {
        (year, month - 1)
    } else {
        (year - 1, 12)
    };
    (prev_year, prev_month, days_in_month(prev_year, prev_month))
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(crate) fn local_civil(epoch_ms: i64) -> Option<(i32, i32, i32, i32, i32)> {
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(epoch_ms as f64));
        if date.get_time().is_nan() {
            return None;
        }
        Some((
            date.get_full_year() as i32,
            date.get_month() as i32 + 1,
            date.get_date() as i32,
            date.get_hours() as i32,
            date.get_minutes() as i32,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        codenomad_host_process::local_clock(epoch_ms.div_euclid(1000))
    }
}
