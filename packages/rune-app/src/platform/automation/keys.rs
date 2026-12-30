//! Keyboard chord parsing and text-to-key translation for Rune live automation.
use rune::{Key, KeyEvent, Mods};

const PUNCTUATION: &str = "`~-_=+[{]}\\|;:'\",<.>/?)!@#$%^&*(";

/// Parse a `codenomad_act` key chord (matching `packages/server-rs/src/automation/actions.rs`)
/// into a `rune::KeyEvent`.
pub(crate) fn parse_chord(chord: &str) -> Result<KeyEvent, String> {
    let parts: Vec<&str> = if chord == "+" {
        vec!["+"]
    } else {
        chord.split('+').map(str::trim).collect()
    };
    if parts.iter().any(|part| part.is_empty()) || !codenomad_client::within_utf16_units(chord, 64)
    {
        return Err(format!("Unknown key {:?}", chord));
    }
    let (&main, modifiers) = parts
        .split_last()
        .ok_or_else(|| format!("Unknown key {:?}", chord))?;

    let mut mods = Mods::default();
    for &part in modifiers {
        match part.to_ascii_lowercase().as_str() {
            "shift" => mods.shift = true,
            "alt" | "option" => mods.alt = true,
            "control" | "ctrl" => {
                mods.ctrl = true;
                if !cfg!(target_os = "macos") {
                    mods.cmd = true;
                }
            }
            "meta" | "cmd" | "command" => {
                mods.logo = true;
                if cfg!(target_os = "macos") {
                    mods.cmd = true;
                }
            }
            "mod" => {
                mods.cmd = true;
                if cfg!(target_os = "macos") {
                    mods.logo = true;
                } else {
                    mods.ctrl = true;
                }
            }
            _ => {
                return Err(format!(
                    "Unknown modifier {:?} in {:?}; use Control, Shift, Alt, Meta or Mod",
                    part, chord
                ));
            }
        }
    }

    let key = parse_key(main, mods)?;
    Ok(KeyEvent { key, mods })
}

fn parse_key(main: &str, mods: Mods) -> Result<Key, String> {
    if main == "Space" {
        return Ok(Key::Text(" ".into()));
    }
    let lower = main.to_ascii_lowercase();
    let named = match lower.as_str() {
        "enter" | "return" => Some(Key::Enter),
        "tab" => Some(Key::Tab),
        "escape" | "esc" => Some(Key::Escape),
        "backspace" => Some(Key::Backspace),
        "delete" | "del" => Some(Key::Delete),
        "arrowup" | "up" => Some(Key::Up),
        "arrowdown" | "down" => Some(Key::Down),
        "arrowleft" | "left" => Some(Key::Left),
        "arrowright" | "right" => Some(Key::Right),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" | "pgup" => Some(Key::PageUp),
        "pagedown" | "pgdn" => Some(Key::PageDown),
        "insert" => Some(Key::Insert),
        "contextmenu" => Some(Key::ContextMenu),
        _ => parse_function_key(&lower),
    };
    if let Some(key) = named {
        return Ok(key);
    }

    let mut chars = main.chars();
    if let (Some(ch), None) = (chars.next(), chars.next())
        && (ch.is_ascii_alphanumeric() || PUNCTUATION.contains(ch))
    {
        if mods.cmd {
            return Ok(Key::Command(ch.to_ascii_lowercase()));
        }
        let emitted = if mods.shift && ch.is_ascii_alphabetic() {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        return Ok(Key::Text(emitted.to_string()));
    }

    Err(format!(
        "Unknown key {:?}; use a character or a key name such as Enter, Escape, Tab or ArrowDown",
        main
    ))
}

fn parse_function_key(lower: &str) -> Option<Key> {
    let rest = lower.strip_prefix('f')?;
    let number: u8 = rest.parse().ok()?;
    (1..=12).contains(&number).then_some(Key::Function(number))
}

/// Build the sequence of `rune::KeyEvent`s to replace or append `text` in a focused Rune `TextEdit`.
/// Sends the normalized text as a single `Key::Text` rather than synthesizing `Key::Enter`, so
/// newlines insert literally in multiline fields and never submit single-line forms.
pub(crate) fn text_key_events(text: &str, clear: bool) -> Vec<KeyEvent> {
    let mut events = Vec::new();
    if clear {
        events.push(KeyEvent {
            key: Key::Command('a'),
            mods: primary_mods(),
        });
        events.push(KeyEvent {
            key: Key::Backspace,
            mods: Mods::default(),
        });
    } else if !text.is_empty() {
        // Collapse any selection at the document end, including in multiline fields.
        events.push(KeyEvent {
            key: Key::End,
            mods: if cfg!(target_os = "macos") {
                Mods::default()
            } else {
                primary_mods()
            },
        });
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if !normalized.is_empty() {
        events.push(KeyEvent {
            key: Key::Text(normalized),
            mods: Mods::default(),
        });
    }
    events
}

pub(super) fn primary_mods() -> Mods {
    Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
}
