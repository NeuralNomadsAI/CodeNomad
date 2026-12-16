use super::symbols::{latex_symbol, subscript, superscript};

const MAX_MATH_DEPTH: usize = 64;

/// Convert common LaTeX math commands, fractions, roots, superscripts and subscripts into
/// readable Unicode math typography.
pub(crate) fn format_math(tex: &str) -> String {
    format_math_depth(tex, 0)
}

fn format_math_depth(tex: &str, depth: usize) -> String {
    if depth >= MAX_MATH_DEPTH {
        return tex.trim().to_owned();
    }
    let mut out = String::with_capacity(tex.len());
    let bytes = tex.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                if !bytes[i].is_ascii_alphabetic() {
                    let Some(ch) = tex[i..].chars().next() else {
                        break;
                    };
                    match ch {
                        ',' | ';' | ':' | ' ' => push_space(&mut out),
                        '!' => {}
                        '\\' => out.push('\n'),
                        '{' | '}' | '$' | '%' | '#' | '_' | '&' => {
                            out.push(ch);
                        }
                        '|' => out.push('‖'),
                        _ => out.push(ch),
                    }
                    i += ch.len_utf8();
                    continue;
                }
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let cmd = &tex[start..i];
                match cmd {
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle"
                    | "textstyle" | "limits" | "nolimits" => {}
                    "quad" | "qquad" => push_space(&mut out),
                    "frac" | "dfrac" | "tfrac" | "cfrac" => {
                        let num = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        let den = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        let scripted = tex[i..].trim_start().starts_with(['^', '_']);
                        if scripted {
                            out.push('(');
                        }
                        if needs_parens(&num) {
                            out.push('(');
                            out.push_str(&num);
                            out.push(')');
                        } else {
                            out.push_str(&num);
                        }
                        out.push('/');
                        if needs_parens(&den) {
                            out.push('(');
                            out.push_str(&den);
                            out.push(')');
                        } else {
                            out.push_str(&den);
                        }
                        if scripted {
                            out.push(')');
                        }
                    }
                    "binom" | "dbinom" | "tbinom" => {
                        if let Some(n) = read_group(tex, &mut i)
                            && let Some(k) = read_group(tex, &mut i)
                        {
                            out.push_str("C(");
                            out.push_str(&format_math_depth(n, depth + 1));
                            out.push_str(", ");
                            out.push_str(&format_math_depth(k, depth + 1));
                            out.push(')');
                        }
                    }
                    "sqrt" => {
                        skip_spaces(bytes, &mut i);
                        if bytes.get(i) == Some(&b'[')
                            && let Some(end_bracket) = tex[i + 1..].find(']')
                        {
                            let deg =
                                format_math_depth(&tex[i + 1..i + 1 + end_bracket], depth + 1);
                            push_script(&mut out, &deg, true);
                            i += end_bracket + 2;
                        }
                        let arg = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        out.push('√');
                        if arg.chars().count() > 1 {
                            out.push('(');
                            out.push_str(&arg);
                            out.push(')');
                        } else {
                            out.push_str(&arg);
                        }
                    }
                    "text" | "textrm" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt"
                    | "operatorname" | "mathcal" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            out.push_str(arg.trim());
                        }
                    }
                    "mathbb" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            for ch in arg.trim().chars() {
                                out.push(match ch {
                                    'R' => 'ℝ',
                                    'N' => 'ℕ',
                                    'Z' => 'ℤ',
                                    'Q' => 'ℚ',
                                    'C' => 'ℂ',
                                    'P' => 'ℙ',
                                    'E' => '𝔼',
                                    other => other,
                                });
                            }
                        }
                    }
                    "hat" | "bar" | "overline" | "tilde" | "vec" | "dot" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            let formatted = format_math_depth(arg, depth + 1);
                            out.push_str(&formatted);
                            if let Some(comb) = match cmd {
                                "hat" => Some('\u{0302}'),
                                "bar" | "overline" => Some('\u{0304}'),
                                "tilde" => Some('\u{0303}'),
                                "vec" => Some('\u{20D7}'),
                                "dot" => Some('\u{0307}'),
                                _ => None,
                            } && formatted.chars().count() == 1
                            {
                                out.push(comb);
                            }
                        }
                    }
                    _ => {
                        if let Some(sym) = latex_symbol(cmd) {
                            out.push_str(sym);
                        } else {
                            out.push_str(&tex[start - 1..i]);
                        }
                    }
                }
            }
            b'^' | b'_' => {
                let sup = bytes[i] == b'^';
                i += 1;
                if let Some(arg) = read_group(tex, &mut i) {
                    let formatted = format_math_depth(arg, depth + 1);
                    push_script(&mut out, &formatted, sup);
                }
            }
            b'{' => {
                if let Some(group) = read_group(tex, &mut i) {
                    let group = format_math_depth(group, depth + 1);
                    if group.chars().count() > 1 && tex[i..].trim_start().starts_with(['^', '_']) {
                        out.push('(');
                        out.push_str(&group);
                        out.push(')');
                    } else {
                        out.push_str(&group);
                    }
                }
            }
            b'}' => {
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b'\n' => {
                push_space(&mut out);
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
            _ => {
                let ch = tex[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out.trim().to_owned()
}

fn skip_spaces(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn read_group<'a>(tex: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = tex.as_bytes();
    skip_spaces(bytes, i);
    if *i >= bytes.len() {
        return None;
    }
    if bytes[*i] == b'{' {
        let start = *i + 1;
        let mut depth = 1usize;
        *i = start;
        while *i < bytes.len() {
            match bytes[*i] {
                b'\\' => {
                    *i += 1;
                    if let Some(ch) = tex[*i..].chars().next() {
                        *i += ch.len_utf8();
                    }
                }
                b'{' => {
                    depth += 1;
                    *i += 1;
                }
                b'}' => {
                    depth -= 1;
                    let end = *i;
                    *i += 1;
                    if depth == 0 {
                        return Some(&tex[start..end]);
                    }
                }
                _ => {
                    if let Some(ch) = tex[*i..].chars().next() {
                        *i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
        }
        return Some(&tex[start..]);
    }
    if bytes[*i] == b'\\' {
        let start = *i;
        *i += 1;
        if *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
            while *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
                *i += 1;
            }
        } else if let Some(ch) = tex[*i..].chars().next() {
            *i += ch.len_utf8();
        }
        return Some(&tex[start..*i]);
    }
    let ch = tex[*i..].chars().next()?;
    let start = *i;
    *i += ch.len_utf8();
    Some(&tex[start..*i])
}

fn needs_parens(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut depth = 0usize;
    for ch in trimmed.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ' ' | '+' | '-' | '=' | '/' | '*' | '×' | '·' | '÷' | '∗' if depth == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with([' ', '\n', '(']) {
        out.push(' ');
    }
}

fn push_script(out: &mut String, text: &str, sup: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mapped: Option<String> = trimmed
        .chars()
        .map(|c| if sup { superscript(c) } else { subscript(c) })
        .collect();
    if let Some(unicode) = mapped {
        out.push_str(&unicode);
    } else {
        out.push(if sup { '^' } else { '_' });
        if trimmed.chars().count() > 1 {
            out.push('(');
            out.push_str(trimmed);
            out.push(')');
        } else {
            out.push_str(trimmed);
        }
    }
}
