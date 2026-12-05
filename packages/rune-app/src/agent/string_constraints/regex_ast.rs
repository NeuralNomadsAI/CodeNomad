use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(super) enum ClassItem {
    Single(u16),
    Range(u16, u16),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
    Deferred,
}

impl ClassItem {
    pub(super) fn matches(&self, u: u16) -> bool {
        match *self {
            Self::Single(x) => u == x,
            Self::Range(lo, hi) => u >= lo && u <= hi,
            Self::Digit => is_digit_u16(u),
            Self::NonDigit => !is_digit_u16(u),
            Self::Word => is_word_u16(u),
            Self::NonWord => !is_word_u16(u),
            Self::Space => is_space_u16(u),
            Self::NonSpace => !is_space_u16(u),
            Self::Deferred => false,
        }
    }

    pub(super) fn matches_icase(&self, u: u16) -> bool {
        match *self {
            Self::Single(x) => eq_u16_icase(u, x),
            Self::Range(lo, hi) => {
                if u >= lo && u <= hi {
                    return true;
                }
                if hi < 128 {
                    if u >= 128 {
                        return false;
                    }
                    let b = u as u8;
                    let cu = u16::from(b.to_ascii_uppercase());
                    let cl = u16::from(b.to_ascii_lowercase());
                    return (cu >= lo && cu <= hi) || (cl >= lo && cl <= hi);
                }
                let cu = es_canonicalize_u16(u);
                (lo..=hi).any(|c| es_canonicalize_u16(c) == cu)
            }
            other => other.matches(u),
        }
    }
}

/// ECMAScript flagless `Canonicalize(ch)` (ECMA-262 22.2.2.8.2): uppercase to a single BMP code
/// unit unless a non-ASCII character would fold into ASCII (e.g. U+017F `ſ` or U+212A `K`).
pub(super) fn es_canonicalize_u16(u: u16) -> u16 {
    if u < 128 {
        return u16::from((u as u8).to_ascii_uppercase());
    }
    let Some(ch) = char::from_u32(u32::from(u)) else {
        return u;
    };
    let mut upper = ch.to_uppercase();
    let (Some(up), None) = (upper.next(), upper.next()) else {
        return u;
    };
    let up_u32 = u32::from(up);
    if up_u32 < 128 || up_u32 > 0xFFFF {
        return u;
    }
    up_u32 as u16
}

pub(super) fn eq_u16_icase(a: u16, b: u16) -> bool {
    a == b || es_canonicalize_u16(a) == es_canonicalize_u16(b)
}

pub(super) fn is_line_terminator_u16(u: u16) -> bool {
    matches!(u, 0x000A | 0x000D | 0x2028 | 0x2029)
}

pub(super) fn is_digit_u16(u: u16) -> bool {
    (0x0030..=0x0039).contains(&u)
}

pub(super) fn is_word_u16(u: u16) -> bool {
    matches!(u, 0x0030..=0x0039 | 0x0041..=0x005A | 0x0061..=0x007A | 0x005F)
}

pub(super) fn is_space_u16(u: u16) -> bool {
    matches!(
        u,
        0x0009..=0x000D
            | 0x0020
            | 0x00A0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

pub(super) fn hex_nibble_u16(u: u16) -> Option<u16> {
    match u {
        0x0030..=0x0039 => Some(u - 0x0030),
        0x0041..=0x0046 => Some(u - 0x0041 + 10),
        0x0061..=0x0066 => Some(u - 0x0061 + 10),
        _ => None,
    }
}

pub(super) enum CaptureNameKind {
    Valid(String),
    Defer,
    Invalid,
}

pub(super) fn decode_capture_name_units(slice: &[u16]) -> Result<Vec<u32>, CaptureNameKind> {
    let mut cps = Vec::with_capacity(slice.len());
    let mut i = 0;
    while i < slice.len() {
        let u = slice[i];
        if u == b'\\' as u16 {
            if slice.get(i + 1).copied() != Some(b'u' as u16) {
                return Err(CaptureNameKind::Invalid);
            }
            if slice.get(i + 2).copied() == Some(b'{' as u16) {
                let mut j = i + 3;
                let mut val: u32 = 0;
                let mut digits = 0usize;
                while j < slice.len() && slice[j] != b'}' as u16 {
                    let Some(h) = hex_nibble_u16(slice[j]) else {
                        return Err(CaptureNameKind::Invalid);
                    };
                    digits += 1;
                    val = val.saturating_mul(16).saturating_add(u32::from(h));
                    if val > 0x10_FFFF {
                        return Err(CaptureNameKind::Invalid);
                    }
                    j += 1;
                }
                if digits == 0 || slice.get(j).copied() != Some(b'}' as u16) {
                    return Err(CaptureNameKind::Invalid);
                }
                cps.push(val);
                i = j + 1;
            } else {
                if i + 6 > slice.len() {
                    return Err(CaptureNameKind::Invalid);
                }
                let mut val: u16 = 0;
                for &d in &slice[i + 2..i + 6] {
                    let Some(h) = hex_nibble_u16(d) else {
                        return Err(CaptureNameKind::Invalid);
                    };
                    val = (val << 4) | h;
                }
                i += 6;
                if (0xD800..=0xDBFF).contains(&val)
                    && i + 6 <= slice.len()
                    && slice[i] == b'\\' as u16
                    && slice[i + 1] == b'u' as u16
                    && slice[i + 2] != b'{' as u16
                {
                    let mut low: u16 = 0;
                    let mut ok_low = true;
                    for &d in &slice[i + 2..i + 6] {
                        if let Some(h) = hex_nibble_u16(d) {
                            low = (low << 4) | h;
                        } else {
                            ok_low = false;
                            break;
                        }
                    }
                    if ok_low && (0xDC00..=0xDFFF).contains(&low) {
                        let cp = 0x1_0000
                            + ((u32::from(val) - 0xD800) << 10)
                            + (u32::from(low) - 0xDC00);
                        cps.push(cp);
                        i += 6;
                        continue;
                    }
                }
                if (0xD800..=0xDFFF).contains(&val) {
                    return Err(CaptureNameKind::Defer);
                }
                cps.push(u32::from(val));
            }
        } else if (0xD800..=0xDBFF).contains(&u) {
            let Some(&low) = slice.get(i + 1) else {
                return Err(CaptureNameKind::Defer);
            };
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(CaptureNameKind::Defer);
            }
            let cp = 0x1_0000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
            cps.push(cp);
            i += 2;
        } else if (0xDC00..=0xDFFF).contains(&u) {
            return Err(CaptureNameKind::Defer);
        } else {
            cps.push(u32::from(u));
            i += 1;
        }
    }
    Ok(cps)
}

pub(super) fn classify_capture_name(slice: &[u16]) -> CaptureNameKind {
    if slice.is_empty() {
        return CaptureNameKind::Invalid;
    }
    let cps = match decode_capture_name_units(slice) {
        Ok(cps) => cps,
        Err(kind) => return kind,
    };
    let mut out = String::with_capacity(cps.len());
    for (idx, cp) in cps.into_iter().enumerate() {
        let Some(ch) = char::from_u32(cp) else {
            return CaptureNameKind::Defer;
        };
        if idx == 0 {
            if ch.is_ascii() {
                if !(ch == '_' || ch == '$' || ch.is_ascii_alphabetic()) {
                    return CaptureNameKind::Invalid;
                }
            } else if !ch.is_alphabetic() {
                return CaptureNameKind::Defer;
            }
        } else if ch.is_ascii() {
            if !(ch == '_' || ch == '$' || ch.is_ascii_alphanumeric()) {
                return CaptureNameKind::Invalid;
            }
        } else if !(ch.is_alphanumeric() || matches!(ch, '\u{200C}' | '\u{200D}')) {
            return CaptureNameKind::Defer;
        }
        out.push(ch);
    }
    CaptureNameKind::Valid(out)
}

#[derive(Clone, Debug)]
pub(super) enum Expr {
    Empty,
    Literal(u16),
    Any,
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
    },
    AssertStart,
    AssertEnd,
    AssertWord(bool),
    Group(Box<Expr>),
    Capture {
        index: usize,
        inner: Box<Expr>,
    },
    Backref(usize),
    NamedBackref(String),
    Lookaround {
        positive: bool,
        behind: bool,
        inner: Box<Expr>,
    },
    Flags {
        ignore_case: Option<bool>,
        multiline: Option<bool>,
        dot_all: Option<bool>,
        inner: Box<Expr>,
    },
    Concat(Vec<Expr>),
    Alt(Vec<Expr>),
    Repeat {
        inner: Box<Expr>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
}
