//! Keyboard chord parser and agent input shortcut guard for native browser previews.
use codenomad_desktop_webview::KeyboardEvent;

#[derive(Clone, Copy)]
struct KeyDef {
    key: &'static str,
    code: &'static str,
    key_code: u32,
    text: Option<&'static str>,
    location: Option<u32>,
}

const MOD_ALT: u32 = 1;
const MOD_CONTROL: u32 = 2;
const MOD_META: u32 = 4;
const MOD_SHIFT: u32 = 8;

fn modifier_def(name: &str) -> Option<(KeyDef, u32)> {
    Some(match name {
        "Alt" => (
            KeyDef {
                key: "Alt",
                code: "AltLeft",
                key_code: 18,
                text: None,
                location: Some(1),
            },
            MOD_ALT,
        ),
        "Control" => (
            KeyDef {
                key: "Control",
                code: "ControlLeft",
                key_code: 17,
                text: None,
                location: Some(1),
            },
            MOD_CONTROL,
        ),
        "Meta" => (
            KeyDef {
                key: "Meta",
                code: "MetaLeft",
                key_code: 91,
                text: None,
                location: Some(1),
            },
            MOD_META,
        ),
        "Shift" => (
            KeyDef {
                key: "Shift",
                code: "ShiftLeft",
                key_code: 16,
                text: None,
                location: Some(1),
            },
            MOD_SHIFT,
        ),
        _ => return None,
    })
}

fn modifier_alias(part: &str, macos: bool) -> Option<&'static str> {
    if part.eq_ignore_ascii_case("mod") {
        Some(if macos { "Meta" } else { "Control" })
    } else if part.eq_ignore_ascii_case("alt") || part.eq_ignore_ascii_case("option") {
        Some("Alt")
    } else if part.eq_ignore_ascii_case("control") || part.eq_ignore_ascii_case("ctrl") {
        Some("Control")
    } else if part.eq_ignore_ascii_case("meta")
        || part.eq_ignore_ascii_case("cmd")
        || part.eq_ignore_ascii_case("command")
    {
        Some("Meta")
    } else if part.eq_ignore_ascii_case("shift") {
        Some("Shift")
    } else {
        None
    }
}

fn named_key(main: &str) -> Option<KeyDef> {
    if main.len() > 11 {
        return None;
    }
    let mut buf = [0u8; 11];
    for (dst, src) in buf.iter_mut().zip(main.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    let canonical = match &buf[..main.len()] {
        b"enter" | b"return" => "Enter",
        b"tab" => "Tab",
        b"escape" | b"esc" => "Escape",
        b"backspace" => "Backspace",
        b"delete" | b"del" => "Delete",
        b"space" | b" " => "Space",
        b"arrowup" | b"up" => "ArrowUp",
        b"arrowdown" | b"down" => "ArrowDown",
        b"arrowleft" | b"left" => "ArrowLeft",
        b"arrowright" | b"right" => "ArrowRight",
        b"home" => "Home",
        b"end" => "End",
        b"pageup" | b"pgup" => "PageUp",
        b"pagedown" | b"pgdn" => "PageDown",
        b"insert" => "Insert",
        b"contextmenu" => "ContextMenu",
        b"f1" => "F1",
        b"f2" => "F2",
        b"f3" => "F3",
        b"f4" => "F4",
        b"f5" => "F5",
        b"f6" => "F6",
        b"f7" => "F7",
        b"f8" => "F8",
        b"f9" => "F9",
        b"f10" => "F10",
        b"f11" => "F11",
        b"f12" => "F12",
        _ => return None,
    };
    Some(match canonical {
        "Enter" => KeyDef {
            key: "Enter",
            code: "Enter",
            key_code: 13,
            text: Some("\r"),
            location: None,
        },
        "Tab" => KeyDef {
            key: "Tab",
            code: "Tab",
            key_code: 9,
            text: None,
            location: None,
        },
        "Escape" => KeyDef {
            key: "Escape",
            code: "Escape",
            key_code: 27,
            text: None,
            location: None,
        },
        "Backspace" => KeyDef {
            key: "Backspace",
            code: "Backspace",
            key_code: 8,
            text: None,
            location: None,
        },
        "Delete" => KeyDef {
            key: "Delete",
            code: "Delete",
            key_code: 46,
            text: None,
            location: None,
        },
        "Space" => KeyDef {
            key: " ",
            code: "Space",
            key_code: 32,
            text: Some(" "),
            location: None,
        },
        "ArrowUp" => KeyDef {
            key: "ArrowUp",
            code: "ArrowUp",
            key_code: 38,
            text: None,
            location: None,
        },
        "ArrowDown" => KeyDef {
            key: "ArrowDown",
            code: "ArrowDown",
            key_code: 40,
            text: None,
            location: None,
        },
        "ArrowLeft" => KeyDef {
            key: "ArrowLeft",
            code: "ArrowLeft",
            key_code: 37,
            text: None,
            location: None,
        },
        "ArrowRight" => KeyDef {
            key: "ArrowRight",
            code: "ArrowRight",
            key_code: 39,
            text: None,
            location: None,
        },
        "Home" => KeyDef {
            key: "Home",
            code: "Home",
            key_code: 36,
            text: None,
            location: None,
        },
        "End" => KeyDef {
            key: "End",
            code: "End",
            key_code: 35,
            text: None,
            location: None,
        },
        "PageUp" => KeyDef {
            key: "PageUp",
            code: "PageUp",
            key_code: 33,
            text: None,
            location: None,
        },
        "PageDown" => KeyDef {
            key: "PageDown",
            code: "PageDown",
            key_code: 34,
            text: None,
            location: None,
        },
        "Insert" => KeyDef {
            key: "Insert",
            code: "Insert",
            key_code: 45,
            text: None,
            location: None,
        },
        "ContextMenu" => KeyDef {
            key: "ContextMenu",
            code: "ContextMenu",
            key_code: 93,
            text: None,
            location: None,
        },
        "F1" => KeyDef {
            key: "F1",
            code: "F1",
            key_code: 112,
            text: None,
            location: None,
        },
        "F2" => KeyDef {
            key: "F2",
            code: "F2",
            key_code: 113,
            text: None,
            location: None,
        },
        "F3" => KeyDef {
            key: "F3",
            code: "F3",
            key_code: 114,
            text: None,
            location: None,
        },
        "F4" => KeyDef {
            key: "F4",
            code: "F4",
            key_code: 115,
            text: None,
            location: None,
        },
        "F5" => KeyDef {
            key: "F5",
            code: "F5",
            key_code: 116,
            text: None,
            location: None,
        },
        "F6" => KeyDef {
            key: "F6",
            code: "F6",
            key_code: 117,
            text: None,
            location: None,
        },
        "F7" => KeyDef {
            key: "F7",
            code: "F7",
            key_code: 118,
            text: None,
            location: None,
        },
        "F8" => KeyDef {
            key: "F8",
            code: "F8",
            key_code: 119,
            text: None,
            location: None,
        },
        "F9" => KeyDef {
            key: "F9",
            code: "F9",
            key_code: 120,
            text: None,
            location: None,
        },
        "F10" => KeyDef {
            key: "F10",
            code: "F10",
            key_code: 121,
            text: None,
            location: None,
        },
        "F11" => KeyDef {
            key: "F11",
            code: "F11",
            key_code: 122,
            text: None,
            location: None,
        },
        "F12" => KeyDef {
            key: "F12",
            code: "F12",
            key_code: 123,
            text: None,
            location: None,
        },
        _ => return None,
    })
}

fn char_key(ch: char, shift: bool) -> Option<(String, String, u32)> {
    if ch.is_ascii_alphabetic() {
        let upper = ch.to_ascii_uppercase();
        let key = if shift { upper } else { ch };
        return Some((key.to_string(), format!("Key{upper}"), upper as u32));
    }
    if let Some((digit, shifted)) = ('0'..='9')
        .zip(")!@#$%^&*(".chars())
        .find(|&(digit, shifted)| ch == digit || ch == shifted)
    {
        let key = if shift { shifted } else { ch };
        return Some((key.to_string(), format!("Digit{digit}"), digit as u32));
    }
    let (_, shifted, code, vk) = [
        ('`', '~', "Backquote", 192),
        ('-', '_', "Minus", 189),
        ('=', '+', "Equal", 187),
        ('[', '{', "BracketLeft", 219),
        (']', '}', "BracketRight", 221),
        ('\\', '|', "Backslash", 220),
        (';', ':', "Semicolon", 186),
        ('\'', '"', "Quote", 222),
        (',', '<', "Comma", 188),
        ('.', '>', "Period", 190),
        ('/', '?', "Slash", 191),
    ]
    .into_iter()
    .find(|&(base, shifted, _, _)| ch == base || ch == shifted)?;
    let key = if shift { shifted } else { ch };
    Some((key.to_string(), code.to_owned(), vk))
}

/// Parses `"Enter"`, `"a"`, `"Shift+Tab"`, `"Control+Shift+K"`, or `"Mod+K"`.
pub(super) fn key_chord(chord: &str) -> Result<Vec<KeyboardEvent>, String> {
    key_chord_for(chord, cfg!(target_os = "macos"))
}

pub(super) fn key_chord_for(chord: &str, macos: bool) -> Result<Vec<KeyboardEvent>, String> {
    let parts: Vec<&str> = if chord == "+" {
        vec!["+"]
    } else {
        chord.split('+').map(str::trim).collect()
    };
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) || chord.len() > 64 {
        return Err(format!("Unknown key {chord:?}"));
    }
    let main = *parts.last().unwrap();
    let mut modifiers: Vec<&'static str> = Vec::new();
    for part in &parts[..parts.len() - 1] {
        let Some(name) = modifier_alias(part, macos) else {
            return Err(format!(
                "Unknown modifier {part:?} in {chord:?}; use Control, Shift, Alt, Meta or Mod"
            ));
        };
        if !modifiers.contains(&name) {
            modifiers.push(name);
        }
    }

    let (key, code, key_code, text, location) = if let Some(def) = named_key(main) {
        (
            def.key.to_owned(),
            def.code.to_owned(),
            def.key_code,
            def.text.map(str::to_owned),
            def.location,
        )
    } else {
        let mut chars = main.chars();
        let Some(ch) = chars.next().filter(|_| chars.next().is_none()) else {
            return Err(format!(
                "Unknown key {main:?}; use a character or a key name such as Enter, Escape, Tab or ArrowDown"
            ));
        };
        let Some((key, code, vk)) = char_key(ch, modifiers.contains(&"Shift")) else {
            return Err(format!(
                "Unknown key {main:?}; use a character or a key name such as Enter, Escape, Tab or ArrowDown"
            ));
        };
        (key.clone(), code, vk, Some(key), None)
    };

    let mut events = Vec::with_capacity(modifiers.len() * 2 + 2);
    let mut bits = 0u32;
    for &name in &modifiers {
        let (def, bit) = modifier_def(name).unwrap();
        bits |= bit;
        events.push(KeyboardEvent {
            kind: "rawKeyDown",
            key: def.key.to_owned(),
            code: def.code.to_owned(),
            windows_virtual_key_code: def.key_code,
            modifiers: bits,
            text: None,
            location: def.location,
        });
    }
    let emitted_text = if bits & !MOD_SHIFT != 0 { None } else { text };
    let down_kind = if emitted_text.is_some() {
        "keyDown"
    } else {
        "rawKeyDown"
    };
    events.push(KeyboardEvent {
        kind: down_kind,
        key: key.clone(),
        code: code.clone(),
        windows_virtual_key_code: key_code,
        modifiers: bits,
        text: emitted_text,
        location,
    });
    events.push(KeyboardEvent {
        kind: "keyUp",
        key,
        code,
        windows_virtual_key_code: key_code,
        modifiers: bits,
        text: None,
        location,
    });
    for &name in modifiers.iter().rev() {
        let (def, bit) = modifier_def(name).unwrap();
        bits &= !bit;
        events.push(KeyboardEvent {
            kind: "keyUp",
            key: def.key.to_owned(),
            code: def.code.to_owned(),
            windows_virtual_key_code: def.key_code,
            modifiers: bits,
            text: None,
            location: def.location,
        });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_us_digits_and_punctuation_keep_the_physical_key_but_type_the_symbol() {
        let chords = ["Shift+a", "Shift+1", "Shift+/", "Shift+=", "Shift+?"]
            .map(|key| key_chord_for(key, false).unwrap());
        let emitted = chords.each_ref().map(|events| {
            let down = &events[1];
            assert_eq!(down.modifiers, MOD_SHIFT);
            assert_eq!(events[2].key, down.key);
            (down.code.as_str(), down.key.as_str(), down.text.as_deref())
        });
        assert_eq!(
            emitted,
            [
                ("KeyA", "A", Some("A")),
                ("Digit1", "!", Some("!")),
                ("Slash", "?", Some("?")),
                ("Equal", "+", Some("+")),
                ("Slash", "?", Some("?")),
            ]
        );
        let shortcut = key_chord_for("Control+Shift+0", false).unwrap();
        assert_eq!(shortcut[2].key, ")");
        assert_eq!(shortcut[2].text, None);
    }

    #[test]
    fn key_chord_parses_plain_shifted_and_modifier_chords() {
        let enter = key_chord("Enter").unwrap();
        assert_eq!(enter.len(), 2);
        assert_eq!(enter[0].kind, "keyDown");
        assert_eq!(enter[0].text.as_deref(), Some("\r"));

        let shifted = key_chord("Shift+a").unwrap();
        assert_eq!(shifted.len(), 4);
        assert_eq!(shifted[1].key, "A");
        assert_eq!(shifted[1].text.as_deref(), Some("A"));
        assert_eq!(shifted[1].modifiers, MOD_SHIFT);

        let mod_k = key_chord_for("Mod+K", false).unwrap();
        assert_eq!(mod_k[0].key, "Control");
        assert_eq!(mod_k[1].text, None);
        assert_eq!(mod_k[1].modifiers, MOD_CONTROL);

        assert!(key_chord("Hyper+K").is_err());
        assert!(key_chord("é").is_err());
    }
}
