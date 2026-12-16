//! Display-only shell command label parsing (mirroring Solid `lib/shell-command-label.ts`)
//! and bounded incremental shell output buffer management (mirroring Solid `stores/shell-store.ts`).

pub(crate) const MAX_SHELL_OUTPUT_DISPLAY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandLabel {
    pub program: String,
    pub args: String,
}

/// Display-only: splits familiar launcher invocations (`npm run ...`, `node ...`, `pwsh -File ...`,
/// `cmd /c ...`, `bash -lc '...'`, `wsl -e ...`) into `(program, args)`. Unfamiliar syntax returns
/// `None` so callers keep the raw command faithful.
pub(crate) fn shell_command_label(command: &str) -> Option<CommandLabel> {
    command_label(command, 0)
}

fn command_label(command: &str, depth: usize) -> Option<CommandLabel> {
    if depth > 4 {
        return None;
    }
    if command.bytes().any(|b| {
        matches!(
            b,
            b'|' | b'&' | b';' | b'<' | b'>' | b'\r' | b'\n' | b'`' | b'$'
        )
    }) {
        return None;
    }
    let tokens = tokenize(command)?;
    if tokens.is_empty() {
        return None;
    }
    let val = |idx: usize| -> &str {
        tokens
            .get(idx)
            .map(|&(s, e)| unquote(&command[s..e]))
            .unwrap_or("")
    };
    let rest = |idx: usize| -> String {
        tokens
            .get(idx)
            .map(|&(s, _)| command[s..].trim().to_owned())
            .unwrap_or_default()
    };

    let first_val = val(0);
    let executable = basename(first_val)
        .to_ascii_lowercase()
        .strip_suffix(".exe")
        .map(str::to_owned)
        .unwrap_or_else(|| basename(first_val).to_ascii_lowercase());

    if executable == "cmd" {
        let payload = rest(2);
        return if val(1).eq_ignore_ascii_case("/c")
            && !payload.starts_with('"')
            && !payload.bytes().any(|b| matches!(b, b'%' | b'!' | b'^'))
        {
            command_label(&payload, depth + 1)
        } else {
            None
        };
    }
    if executable == "wsl" {
        return if val(1) == "-e" {
            command_label(&rest(2), depth + 1)
        } else {
            None
        };
    }
    if matches!(executable.as_str(), "bash" | "sh" | "zsh") {
        let third_raw = tokens.get(2).map(|&(s, e)| &command[s..e]).unwrap_or("");
        if val(1) != "-lc" || tokens.len() != 3 || !third_raw.starts_with('\'') {
            return None;
        }
        let payload = val(2);
        if payload.bytes().any(|b| {
            matches!(
                b,
                b'\\' | b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'#' | b'~'
            )
        }) {
            return None;
        }
        return command_label(payload, depth + 1);
    }
    if matches!(executable.as_str(), "pwsh" | "powershell") {
        let file = if val(1).eq_ignore_ascii_case("-noprofile") {
            2
        } else {
            1
        };
        let script = val(file + 1);
        if !val(file).eq_ignore_ascii_case("-file")
            || script.is_empty()
            || script.starts_with('-')
            || is_env_assignment(script)
        {
            return None;
        }
        return Some(CommandLabel {
            program: basename(script).to_owned(),
            args: rest(file + 2),
        });
    }
    if is_env_assignment(first_val) {
        return None;
    }
    if matches!(executable.as_str(), "node" | "python" | "python3" | "ruby")
        && tokens.len() >= 2
        && !val(1).starts_with('-')
    {
        let start = tokens[0].0;
        let end = tokens[1].1;
        return Some(CommandLabel {
            program: command[start..end].trim().to_owned(),
            args: rest(2),
        });
    }
    if executable == "npm" && val(1) == "run" && tokens.len() >= 3 && !val(2).starts_with('-') {
        let start = tokens[0].0;
        let end = tokens[2].1;
        return Some(CommandLabel {
            program: command[start..end].trim().to_owned(),
            args: rest(3),
        });
    }
    None
}

fn tokenize(command: &str) -> Option<Vec<(usize, usize)>> {
    let bytes = command.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            i += 1;
        } else {
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'"'
                && bytes[i] != b'\''
            {
                i += 1;
            }
        }
        // Adjacent tokens without whitespace (e.g. foo"bar") stay raw like Solid.
        if i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            return None;
        }
        tokens.push((start, i));
    }
    Some(tokens)
}

fn unquote(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Appends incremental output while enforcing a 4 MiB sliding display window without splitting
/// UTF-8 codepoints or ANSI escape sequences (mirroring Solid `appendShellOutput`).
pub(crate) fn append_shell_output(current: &str, chunk: &str) -> (String, bool) {
    let mut combined = String::with_capacity(current.len().saturating_add(chunk.len()));
    combined.push_str(current);
    combined.push_str(chunk);
    if combined.len() <= MAX_SHELL_OUTPUT_DISPLAY_BYTES {
        return (combined, false);
    }

    let mut start = combined.len() - MAX_SHELL_OUTPUT_DISPLAY_BYTES;
    while start < combined.len() && !combined.is_char_boundary(start) {
        start += 1;
    }
    let bytes = combined.as_bytes();
    if start + 1 < bytes.len() && bytes[start] == 0x1b && bytes[start + 1] == b'\\' {
        start += 2;
    } else if start > 0 && bytes[start] == b'\\' && bytes[start - 1] == 0x1b {
        start += 1;
    }
    if let Some(escape) = bytes[..start].iter().rposition(|&b| b == 0x1b) {
        let next = bytes.get(escape + 1).copied();
        let (control_seq, end) = match next {
            Some(b'[') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    (b == 0x18 || b == 0x1a || (0x40..=0x7e).contains(&b)).then_some(idx + 1)
                });
                (true, end)
            }
            Some(b']') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    if b == 0x07 || b == 0x18 || b == 0x1a {
                        Some(idx + 1)
                    } else if b == 0x1b && bytes.get(idx + 1) == Some(&b'\\') {
                        Some(idx + 2)
                    } else {
                        None
                    }
                });
                (true, end)
            }
            Some(b'P' | b'X' | b'^' | b'_') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    if b == 0x18 || b == 0x1a {
                        Some(idx + 1)
                    } else if b == 0x1b && bytes.get(idx + 1) == Some(&b'\\') {
                        Some(idx + 2)
                    } else {
                        None
                    }
                });
                (true, end)
            }
            _ => (false, None),
        };
        if control_seq {
            if let Some(seq_end) = end {
                if seq_end >= start {
                    start = seq_end;
                }
            } else if escape < start {
                start = bytes.len();
            }
        }
    }
    while start < combined.len() && !combined.is_char_boundary(start) {
        start += 1;
    }
    (combined[start..].to_owned(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_familiar_command_labels_and_keeps_raw_for_pipes() {
        assert_eq!(
            shell_command_label("npm run dev -- --port 3000"),
            Some(CommandLabel {
                program: "npm run dev".into(),
                args: "-- --port 3000".into(),
            })
        );
        assert_eq!(
            shell_command_label("pwsh -NoProfile -File scripts/watch.ps1 -Fast"),
            Some(CommandLabel {
                program: "watch.ps1".into(),
                args: "-Fast".into(),
            })
        );
        assert_eq!(
            shell_command_label("bash -lc 'node server.mjs --port 8080'"),
            Some(CommandLabel {
                program: "node server.mjs".into(),
                args: "--port 8080".into(),
            })
        );
        assert_eq!(shell_command_label("cargo test | tee out.log"), None);
        assert_eq!(shell_command_label("FOO=bar node app.js"), None);
    }

    #[test]
    fn append_shell_output_preserves_small_text_and_trims_cleanly_at_cap() {
        let (out, trunc) = append_shell_output("hello ", "world");
        assert_eq!(out, "hello world");
        assert!(!trunc);

        let big = "a".repeat(MAX_SHELL_OUTPUT_DISPLAY_BYTES);
        let (trimmed, trunc) = append_shell_output(&big, "\x1b[32mok\x1b[0m");
        assert!(trunc);
        assert!(trimmed.ends_with("\x1b[32mok\x1b[0m"));
        assert!(trimmed.len() <= MAX_SHELL_OUTPUT_DISPLAY_BYTES);
    }
}
