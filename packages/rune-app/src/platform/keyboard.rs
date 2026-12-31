//! Display names only. Bindings keep their layout-independent physical slots.
use rune::PhysicalKeyCode;

const SLOTS: &str = "1234567890[]";
const KEYS: [PhysicalKeyCode; 12] = {
    use PhysicalKeyCode::{
        BracketLeft, BracketRight, Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7,
        Digit8, Digit9,
    };
    [
        Digit1,
        Digit2,
        Digit3,
        Digit4,
        Digit5,
        Digit6,
        Digit7,
        Digit8,
        Digit9,
        Digit0,
        BracketLeft,
        BracketRight,
    ]
};

pub(crate) use native::{label, name, poll};

#[cfg(any(
    test,
    windows,
    target_os = "macos",
    all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "redox"
        ))
    )
))]
fn glyph_from_keycap(keycap: &str) -> Option<char> {
    let mut chars = keycap.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch.is_control() || ch.is_whitespace() {
        return None;
    }
    ch.to_lowercase().next()
}

#[cfg(any(
    windows,
    target_os = "macos",
    all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "redox"
        ))
    )
))]
fn rune_slot_glyph(key: PhysicalKeyCode) -> Option<char> {
    let keycap = rune::Shortcut::from_physical_key(key, rune::Mods::default())
        .ok()?
        .keycaps()
        .pop()?;
    glyph_from_keycap(&keycap)
}

pub(crate) fn physical_slot(key: PhysicalKeyCode) -> Option<char> {
    let index = KEYS.iter().position(|slot| *slot == key)?;
    SLOTS.chars().nth(index)
}

// A dead key can reach the Windows host without producing a logical KeyEvent.
// Decode modified physical slots so callers can route them through normal shortcut handling.
#[cfg(windows)]
pub(crate) fn dead_key_event(event: &rune::WindowEvent) -> Option<(rune::KeyEvent, bool)> {
    let rune::WindowEvent::Key(raw) = event else {
        return None;
    };
    if !raw.pressed
        || !raw.mods.ctrl
        || raw.mods.alt
        || raw.mods.logo
        || !matches!(
            raw.logical_key,
            rune::LogicalKey::Dead(_) | rune::LogicalKey::Unidentified(_)
        )
    {
        return None;
    }
    let rune::PhysicalKey::Code(code) = raw.physical_key else {
        return None;
    };
    let slot = physical_slot(code)?;
    Some((
        rune::KeyEvent {
            key: rune::Key::Command(slot),
            mods: raw.mods,
        },
        raw.repeat,
    ))
}

#[cfg(any(
    windows,
    all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "redox"
        ))
    )
))]
mod native {
    use std::cell::Cell;

    std::thread_local! {
        static SEEN: [Cell<Option<u64>>; 2] = const { [Cell::new(None), Cell::new(None)] };
    }

    pub(crate) fn label(slot: char) -> Option<char> {
        let index = super::SLOTS.find(slot)?;
        super::rune_slot_glyph(super::KEYS[index])
    }

    #[cfg(windows)]
    pub(crate) fn name() -> Option<String> {
        let _ = rune::keyboard_layout_generation();
        win_name::read()
    }

    #[cfg(not(windows))]
    pub(crate) fn name() -> Option<String> {
        None
    }

    pub(crate) fn poll(settings: bool, tx: &mut rune::Tx) -> bool {
        #[cfg(windows)]
        if settings {
            // Covers layout switches while focused in the Shortcuts filter input,
            // where Rune skips invalidating the window.
            tx.wake_after(std::time::Duration::from_millis(300));
        }
        #[cfg(not(windows))]
        let _ = tx;
        let generation = rune::keyboard_layout_generation();
        SEEN.with(|seen| {
            seen[usize::from(settings)]
                .replace(Some(generation))
                .is_some_and(|prev| prev != generation)
        })
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    mod win_name {
        use std::cell::RefCell;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetKeyboardLayoutNameW(name: *mut u16) -> i32;
        }
        #[link(name = "advapi32")]
        unsafe extern "system" {
            fn RegGetValueW(
                key: isize,
                path: *const u16,
                value: *const u16,
                flags: u32,
                kind: *mut u32,
                data: *mut u16,
                size: *mut u32,
            ) -> i32;
        }
        #[link(name = "shlwapi")]
        unsafe extern "system" {
            fn SHLoadIndirectString(
                source: *const u16,
                output: *mut u16,
                count: u32,
                reserved: *mut usize,
            ) -> i32;
        }

        std::thread_local! {
            static NAME: RefCell<Option<([u16; 9], Option<String>)>> = const { RefCell::new(None) };
        }

        pub(super) fn read() -> Option<String> {
            let mut klid = [0u16; 9];
            // SAFETY: KL_NAMELENGTH includes the terminating NUL.
            if unsafe { GetKeyboardLayoutNameW(klid.as_mut_ptr()) } == 0 {
                return None;
            }
            NAME.with_borrow_mut(|cache| {
                if let Some((cached_klid, cached_name)) = cache.as_ref()
                    && *cached_klid == klid
                {
                    return cached_name.clone();
                }
                let resolved = display_name(&klid);
                *cache = Some((klid, resolved.clone()));
                resolved
            })
        }

        fn display_name(klid: &[u16; 9]) -> Option<String> {
            let klid = String::from_utf16(&klid[..8]).ok()?;
            let path: Vec<_> =
                format!("SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts\\{klid}\0")
                    .encode_utf16()
                    .collect();
            if let Some(source) = value(&path, "Layout Display Name") {
                let mut output = [0u16; 256];
                // SAFETY: NUL-terminated system resource reference, capacity in UTF-16 units.
                if unsafe {
                    SHLoadIndirectString(
                        source.as_ptr(),
                        output.as_mut_ptr(),
                        output.len() as u32,
                        std::ptr::null_mut(),
                    )
                } == 0
                    && let Some(localized) = decode(&output)
                {
                    return Some(localized);
                }
            }
            decode(&value(&path, "Layout Text")?)
        }

        fn value(path: &[u16], key: &str) -> Option<[u16; 256]> {
            let value: Vec<_> = key.encode_utf16().chain([0]).collect();
            let mut buf = [0u16; 256];
            let mut size = size_of_val(&buf) as u32;
            // SAFETY: HKLM, NUL-terminated inputs, REG_SZ only, output size in bytes.
            let status = unsafe {
                RegGetValueW(
                    0x80000002u32 as i32 as isize,
                    path.as_ptr(),
                    value.as_ptr(),
                    2,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr(),
                    &mut size,
                )
            };
            (status == 0 && buf.contains(&0)).then_some(buf)
        }

        fn decode(buf: &[u16]) -> Option<String> {
            let end = buf.iter().position(|&c| c == 0)?;
            String::from_utf16(&buf[..end])
                .ok()
                .filter(|s| !s.is_empty())
        }
    }
}

// Neither platform announces a layout change: an active window reads it again.
#[cfg(any(target_os = "macos", target_arch = "wasm32"))]
mod native {
    use codenomad_client::runtime::Instant;
    use std::{
        cell::{Cell, RefCell},
        time::Duration,
    };

    #[derive(Clone, Default)]
    struct Layout {
        id: usize,
        name: Option<String>,
        keys: [Option<char>; 12],
    }

    std::thread_local! {
        static LAYOUT: RefCell<Layout> = RefCell::default();
        static CURRENT: RefCell<Layout> = RefCell::new(read());
        static SEEN: [Cell<usize>; 2] = const { [Cell::new(0), Cell::new(0)] };
        static CHECKED: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub(crate) fn label(slot: char) -> Option<char> {
        let index = super::SLOTS.find(slot)?;
        CURRENT.with_borrow(|layout| layout.keys[index])
    }

    pub(crate) fn name() -> Option<String> {
        CURRENT.with_borrow(|layout| layout.name.clone())
    }

    pub(crate) fn poll(settings: bool, tx: &mut rune::Tx) -> bool {
        let id = id();
        if id == 0 {
            return false;
        }
        if settings {
            tx.wake_after(Duration::from_millis(300));
        }
        if CURRENT.with_borrow(|layout| layout.id != id) {
            CURRENT.set(read());
        }
        SEEN.with(|seen| seen[usize::from(settings)].replace(id) != id)
    }

    fn id() -> usize {
        if CHECKED
            .get()
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            CHECKED.set(Some(Instant::now()));
            refresh();
        }
        LAYOUT.with_borrow(|layout| layout.id)
    }

    fn read() -> Layout {
        LAYOUT.with_borrow(Clone::clone)
    }

    fn store(keys: [Option<char>; 12]) {
        LAYOUT.with_borrow_mut(|layout| {
            if layout.keys != keys {
                layout.id += 1;
                layout.keys = keys;
            }
        });
    }

    // Rune translates keycaps on the main thread and falls back to US ones elsewhere.
    #[cfg(target_os = "macos")]
    fn refresh() {
        store(super::KEYS.map(super::rune_slot_glyph));
    }

    #[cfg(target_arch = "wasm32")]
    fn refresh() {
        wasm_bindgen_futures::spawn_local(async {
            if let Ok(glyphs) = web::slot_glyphs().await
                && let Some(glyphs) = glyphs.as_string()
            {
                let mut glyphs = glyphs.chars();
                store(std::array::from_fn(|_| {
                    glyphs.next().filter(|c| !c.is_whitespace())
                }));
            }
        });
    }

    // Chromium only; other browsers keep the US names.
    #[cfg(target_arch = "wasm32")]
    mod web {
        use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

        #[wasm_bindgen(inline_js = r#"
export async function slotGlyphs() {
    const map = await navigator.keyboard?.getLayoutMap?.()
    const codes = [...'1234567890'].map(digit => 'Digit' + digit).concat('BracketLeft', 'BracketRight')
    return map?.size ? codes.map(code => (map.get(code) || ' ')[0]).join('') : null
}
"#)]
        extern "C" {
            #[wasm_bindgen(catch, js_name = slotGlyphs)]
            pub(super) async fn slot_glyphs() -> Result<JsValue, JsValue>;
        }
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    target_arch = "wasm32",
    all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "redox"
        ))
    )
)))]
mod native {
    pub(crate) fn label(_slot: char) -> Option<char> {
        None
    }

    pub(crate) fn name() -> Option<String> {
        None
    }

    pub(crate) fn poll(_settings: bool, _tx: &mut rune::Tx) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{glyph_from_keycap, physical_slot};
    use rune::PhysicalKeyCode;

    #[test]
    fn physical_slot_maps_digits_and_brackets_only() {
        assert_eq!(physical_slot(PhysicalKeyCode::BracketLeft), Some('['));
        assert_eq!(physical_slot(PhysicalKeyCode::BracketRight), Some(']'));
        assert_eq!(physical_slot(PhysicalKeyCode::Digit0), Some('0'));
        assert_eq!(physical_slot(PhysicalKeyCode::Digit9), Some('9'));
        assert_eq!(physical_slot(PhysicalKeyCode::KeyA), None);
    }

    #[test]
    fn glyph_from_keycap_lowercases_single_printable_glyphs_and_rejects_names() {
        assert_eq!(glyph_from_keycap("&"), Some('&'));
        assert_eq!(glyph_from_keycap("É"), Some('é'));
        assert_eq!(glyph_from_keycap("^"), Some('^'));
        assert_eq!(glyph_from_keycap("1"), Some('1'));
        assert_eq!(glyph_from_keycap(""), None);
        assert_eq!(glyph_from_keycap(" "), None);
        assert_eq!(glyph_from_keycap("\t"), None);
        assert_eq!(glyph_from_keycap("Space"), None);
    }
}
