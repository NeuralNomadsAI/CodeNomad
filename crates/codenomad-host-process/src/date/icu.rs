//! Windows 10 1903+ ships ICU in System32. Resolve exports at runtime for older hosts.
use std::{
    collections::HashMap,
    ffi::{CString, c_void},
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::FreeLibrary,
    Globalization::{UDAT_PATTERN, UErrorCode, UFieldPosition},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

type Proc = unsafe extern "system" fn() -> isize;
type Handle = *mut *mut c_void;
type Close = unsafe extern "C" fn(Handle);
type DefaultZone = unsafe extern "C" fn(*mut u16, i32, *mut UErrorCode) -> i32;
type OpenZones = unsafe extern "C" fn(*mut UErrorCode) -> Handle;
type EnumNext = unsafe extern "C" fn(Handle, *mut i32, *mut UErrorCode) -> *const u16;
type CanonicalZone =
    unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i8, *mut UErrorCode) -> i32;
type PatternOpen = unsafe extern "C" fn(*const u8, *mut UErrorCode) -> Handle;
type PatternBest =
    unsafe extern "C" fn(Handle, *const u16, i32, *mut u16, i32, *mut UErrorCode) -> i32;
type DateOpen = unsafe extern "C" fn(
    i32,
    i32,
    *const u8,
    *const u16,
    i32,
    *const u16,
    i32,
    *mut UErrorCode,
) -> Handle;
type DateFormat = unsafe extern "C" fn(
    *const *const c_void,
    f64,
    *mut u16,
    i32,
    *mut UFieldPosition,
    *mut UErrorCode,
) -> i32;

struct Icu {
    open_pattern: PatternOpen,
    best_pattern: PatternBest,
    close_pattern: Close,
    open_date: DateOpen,
    format_date: DateFormat,
    close_date: Close,
    default_zone: Option<DefaultZone>,
    open_zones: Option<OpenZones>,
    enum_next: Option<EnumNext>,
    close_enum: Option<Close>,
    canonical_zone: Option<CanonicalZone>,
    system_zones: OnceLock<Option<HashMap<String, Vec<u16>>>>,
}

static ICU: OnceLock<Option<Icu>> = OnceLock::new();

impl Icu {
    fn load() -> Option<Self> {
        // Only system exports are loaded. Signatures match Win32::Globalization's ICU ABI.
        unsafe {
            let module = LoadLibraryExW(
                windows_sys::w!("icu.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            let loaded = (|| {
                let get = |name: &std::ffi::CStr| GetProcAddress(module, name.as_ptr().cast());
                Some(Self {
                    open_pattern: std::mem::transmute::<Proc, PatternOpen>(get(c"udatpg_open")?),
                    best_pattern: std::mem::transmute::<Proc, PatternBest>(get(
                        c"udatpg_getBestPattern",
                    )?),
                    close_pattern: std::mem::transmute::<Proc, Close>(get(c"udatpg_close")?),
                    open_date: std::mem::transmute::<Proc, DateOpen>(get(c"udat_open")?),
                    format_date: std::mem::transmute::<Proc, DateFormat>(get(c"udat_format")?),
                    close_date: std::mem::transmute::<Proc, Close>(get(c"udat_close")?),
                    default_zone: get(c"ucal_getDefaultTimeZone")
                        .map(|symbol| std::mem::transmute::<Proc, DefaultZone>(symbol)),
                    open_zones: get(c"ucal_openTimeZones")
                        .map(|symbol| std::mem::transmute::<Proc, OpenZones>(symbol)),
                    enum_next: get(c"uenum_unext")
                        .map(|symbol| std::mem::transmute::<Proc, EnumNext>(symbol)),
                    close_enum: get(c"uenum_close")
                        .map(|symbol| std::mem::transmute::<Proc, Close>(symbol)),
                    canonical_zone: get(c"ucal_getCanonicalTimeZoneID")
                        .map(|symbol| std::mem::transmute::<Proc, CanonicalZone>(symbol)),
                    system_zones: OnceLock::new(),
                })
            })();
            if loaded.is_none() {
                FreeLibrary(module);
            }
            // A successful load owns one module reference for the cached function pointers.
            loaded
        }
    }
}

pub(super) fn timezone() -> Option<String> {
    let query = ICU.get_or_init(Icu::load).as_ref()?.default_zone?;
    let mut text = [0; 128];
    let mut status = 0;
    // ICU writes at most the advertised capacity; the returned length excludes the terminator.
    let len = unsafe { query(text.as_mut_ptr(), text.len() as i32, &mut status) };
    (status <= 0 && len > 0)
        .then(|| String::from_utf16(text.get(..len as usize)?).ok())
        .flatten()
}

pub(super) fn month_day(millis: f64, locale: &str) -> Option<String> {
    format(millis, locale, "MMMd", None)
}

const UDAT_NONE: i32 = -1;
const UDAT_MEDIUM: i32 = 2;
const UDAT_SHORT: i32 = 3;

/// Format an epoch timestamp with ICU's `UDAT_MEDIUM` date + `UDAT_SHORT` time (no seconds),
/// matching `Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short", timeZone })`.
pub(super) fn medium_date_short_time(
    millis: f64,
    locale: &str,
    zone: Option<&str>,
) -> Option<String> {
    format_styled_with_fallback(millis, locale, zone, UDAT_SHORT, UDAT_MEDIUM)
}

/// Format an epoch timestamp with ICU's `UDAT_MEDIUM` date only (no time),
/// matching `Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone })`.
pub(super) fn medium_date(millis: f64, locale: &str, zone: Option<&str>) -> Option<String> {
    format_styled_with_fallback(millis, locale, zone, UDAT_NONE, UDAT_MEDIUM)
}

fn format_styled_with_fallback(
    millis: f64,
    locale: &str,
    zone: Option<&str>,
    time_style: i32,
    date_style: i32,
) -> Option<String> {
    let icu = ICU.get_or_init(Icu::load).as_ref()?;
    let locale = CString::new(locale).ok()?;
    let locale_ptr = locale.as_ptr().cast();
    let zone_utf16 = zone.and_then(|z| icu.resolve_zone(z));
    icu.format_styled(
        millis,
        locale_ptr,
        zone_utf16.as_deref(),
        time_style,
        date_style,
    )
    .or_else(|| {
        zone_utf16
            .is_some()
            .then(|| icu.format_styled(millis, locale_ptr, None, time_style, date_style))
            .flatten()
    })
}

fn parse_offset_hm(text: &str) -> Option<(char, u8, u8)> {
    if !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let sign = match *bytes.first()? {
        b'+' => '+',
        b'-' => '-',
        _ => return None,
    };
    let (hour, minute) = match bytes.len() {
        3 => (text[1..3].parse::<u8>().ok()?, 0),
        5 => (
            text[1..3].parse::<u8>().ok()?,
            text[3..5].parse::<u8>().ok()?,
        ),
        6 if bytes[3] == b':' => (
            text[1..3].parse::<u8>().ok()?,
            text[4..6].parse::<u8>().ok()?,
        ),
        _ => return None,
    };
    (hour < 24 && minute < 60).then_some((sign, hour, minute))
}

fn normalized_fixed_offset(zone: &str) -> Option<String> {
    if !zone.is_ascii() {
        return None;
    }
    if zone.eq_ignore_ascii_case("UTC") {
        return Some("UTC".to_owned());
    }
    if zone.eq_ignore_ascii_case("GMT") {
        return Some("GMT".to_owned());
    }
    let rest = if zone.len() > 3
        && (zone[..3].eq_ignore_ascii_case("GMT") || zone[..3].eq_ignore_ascii_case("UTC"))
    {
        &zone[3..]
    } else {
        zone
    };
    let (sign, hour, minute) = parse_offset_hm(rest)?;
    Some(format!("GMT{sign}{hour:02}:{minute:02}"))
}

pub(super) fn format(
    millis: f64,
    locale: &str,
    skeleton: &str,
    zone: Option<&str>,
) -> Option<String> {
    let icu = ICU.get_or_init(Icu::load).as_ref()?;
    let locale = CString::new(locale).ok()?;
    let locale = locale.as_ptr().cast();
    let skeleton = skeleton.encode_utf16().collect::<Vec<_>>();
    let zone = zone.map(|zone| zone.encode_utf16().collect::<Vec<_>>());
    let mut pattern = [0; 128];
    let mut status = 0;
    // Each handle belongs to this call. The null zone asks ICU for the user's default zone.
    unsafe {
        let generator = (icu.open_pattern)(locale, &mut status);
        if generator.is_null() {
            return None;
        }
        let len = (icu.best_pattern)(
            generator,
            skeleton.as_ptr(),
            skeleton.len() as i32,
            pattern.as_mut_ptr(),
            pattern.len() as i32,
            &mut status,
        );
        (icu.close_pattern)(generator);
        if status > 0 || len <= 0 || len as usize >= pattern.len() {
            return None;
        }
        icu.format(millis, locale, zone.as_deref(), &pattern[..len as usize])
    }
}

impl Icu {
    fn load_system_zones(&self) -> Option<HashMap<String, Vec<u16>>> {
        let (open, next, close) = (self.open_zones?, self.enum_next?, self.close_enum?);
        let mut status = 0;
        let handle = unsafe { open(&mut status) };
        if status > 0 || handle.is_null() {
            return None;
        }
        let mut zones = HashMap::new();
        loop {
            let mut len = 0;
            let mut next_status = 0;
            let ptr = unsafe { next(handle, &mut len, &mut next_status) };
            if next_status > 0 || ptr.is_null() {
                break;
            }
            if let Ok(len) = usize::try_from(len)
                && len > 0
            {
                let utf16 = unsafe { std::slice::from_raw_parts(ptr, len) };
                if let Ok(name) = String::from_utf16(utf16) {
                    zones
                        .entry(name.to_ascii_lowercase())
                        .or_insert_with(|| utf16.to_vec());
                }
            }
        }
        unsafe { close(handle) };
        (!zones.is_empty()).then_some(zones)
    }

    /// Normalize a caller timezone for ICU or return `None` to fall back to the host default.
    /// Numeric offsets (`+05`, `+0545`, `+05:45`) normalize to `GMT±HH:MM`; IANA/ICU names match
    /// case-insensitively against ICU's system zones so unknown names never silently become UTC.
    fn resolve_zone(&self, zone: &str) -> Option<Vec<u16>> {
        let trimmed = zone.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(fixed) = normalized_fixed_offset(trimmed) {
            return Some(fixed.encode_utf16().collect());
        }
        if let Some(zones) = self
            .system_zones
            .get_or_init(|| self.load_system_zones())
            .as_ref()
        {
            return zones.get(&trimmed.to_ascii_lowercase()).cloned();
        }
        let encoded: Vec<u16> = trimmed.encode_utf16().collect();
        let Some(canonical) = self.canonical_zone else {
            return Some(encoded);
        };
        let mut out = [0u16; 128];
        let mut is_system: i8 = 0;
        let mut status = 0;
        // ICU reads at most `encoded.len()` UTF-16 code units and writes at most `out.len()`.
        let len = unsafe {
            canonical(
                encoded.as_ptr(),
                i32::try_from(encoded.len()).ok()?,
                out.as_mut_ptr(),
                out.len() as i32,
                &mut is_system,
                &mut status,
            )
        };
        if status > 0 || len <= 0 || is_system == 0 {
            return None;
        }
        let slice = out.get(..len as usize)?;
        let resolved = String::from_utf16(slice).ok()?;
        (resolved != "Etc/Unknown").then(|| slice.to_vec())
    }

    fn format(
        &self,
        millis: f64,
        locale: *const u8,
        zone: Option<&[u16]>,
        pattern: &[u16],
    ) -> Option<String> {
        let mut status = 0;
        let mut text = [0; 128];
        // ICU owns the formatter until it is closed here; a null zone uses the local timezone.
        unsafe {
            let format = (self.open_date)(
                UDAT_PATTERN,
                UDAT_PATTERN,
                locale,
                zone.map_or(null(), |zone| zone.as_ptr()),
                zone.map_or(0, |zone| zone.len() as i32),
                pattern.as_ptr(),
                pattern.len() as i32,
                &mut status,
            );
            if format.is_null() {
                return None;
            }
            let len = (self.format_date)(
                format.cast(),
                millis,
                text.as_mut_ptr(),
                text.len() as i32,
                null_mut(),
                &mut status,
            );
            (self.close_date)(format);
            if status > 0 || len <= 0 {
                return None;
            }
            String::from_utf16(text.get(..len as usize)?).ok()
        }
    }

    fn format_styled(
        &self,
        millis: f64,
        locale: *const u8,
        zone: Option<&[u16]>,
        time_style: i32,
        date_style: i32,
    ) -> Option<String> {
        let mut status = 0;
        let mut text = [0; 128];
        // ICU owns the formatter until closed; a null zone uses the host's default timezone.
        unsafe {
            let format = (self.open_date)(
                time_style,
                date_style,
                locale,
                zone.map_or(null(), |zone| zone.as_ptr()),
                zone.map_or(0, |zone| zone.len() as i32),
                null(),
                0,
                &mut status,
            );
            if format.is_null() {
                return None;
            }
            let len = (self.format_date)(
                format.cast(),
                millis,
                text.as_mut_ptr(),
                text.len() as i32,
                null_mut(),
                &mut status,
            );
            (self.close_date)(format);
            if status > 0 || len <= 0 {
                return None;
            }
            String::from_utf16(text.get(..len as usize)?).ok()
        }
    }
}
