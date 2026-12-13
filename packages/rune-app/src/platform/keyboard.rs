//! Display names only. Bindings keep their layout-independent physical slots.
use std::cell::{Cell, RefCell};

const SLOTS: &str = "1234567890[]";

#[derive(Default)]
struct Layout {
    id: usize,
    name: Option<String>,
    keys: [Option<char>; 12],
}

std::thread_local! {
    static CURRENT: RefCell<Layout> = RefCell::new(native::read());
    static SEEN: [Cell<usize>; 2] = [Cell::new(0), Cell::new(0)];
}

pub(crate) fn label(slot: char) -> Option<char> {
    let index = SLOTS.find(slot)?;
    CURRENT.with_borrow(|layout| layout.keys[index])
}

pub(crate) fn name() -> Option<String> {
    CURRENT.with_borrow(|layout| layout.name.clone())
}

pub(crate) fn poll(settings: bool, tx: &mut rune::Tx) -> bool {
    let id = native::id();
    if id == 0 {
        return false;
    }
    if settings {
        tx.wake_after(std::time::Duration::from_millis(300));
    }
    if CURRENT.with_borrow(|layout| layout.id != id) {
        CURRENT.set(native::read());
    }
    SEEN.with(|seen| seen[usize::from(settings)].replace(id) != id)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use super::Layout;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetKeyboardLayout(thread: u32) -> usize;
        fn GetKeyboardLayoutNameW(name: *mut u16) -> i32;
        fn MapVirtualKeyExW(code: u32, mode: u32, layout: usize) -> u32;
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

    pub(super) fn id() -> usize {
        // SAFETY: zero selects the calling UI thread.
        unsafe { GetKeyboardLayout(0) }
    }

    fn name() -> Option<String> {
        let mut klid = [0u16; 9];
        // SAFETY: KL_NAMELENGTH includes the terminating NUL.
        if unsafe { GetKeyboardLayoutNameW(klid.as_mut_ptr()) } == 0 {
            return None;
        }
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

    pub(super) fn read() -> Layout {
        let id = id();
        let keys = [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 26, 27].map(|scan| {
            // SAFETY: MAPVK_VSC_TO_VK then MAPVK_VK_TO_CHAR. The low word
            // holds the unshifted glyph even for dead keys; composition is untouched.
            let ch = unsafe { MapVirtualKeyExW(MapVirtualKeyExW(scan, 1, id), 2, id) };
            char::from_u32(ch & 0xffff).filter(|c| !c.is_control() && !c.is_whitespace())
        });
        Layout {
            id,
            name: name(),
            keys,
        }
    }
}

#[cfg(not(windows))]
mod native {
    pub(super) fn id() -> usize {
        0
    }
    pub(super) fn read() -> super::Layout {
        super::Layout::default()
    }
}
