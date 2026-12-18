//! QR data masking, BCH format/version information encoding, and ISO/IEC 18004 penalty scoring.

pub(super) fn mask_condition(mask: u16, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => ((r / 2) + (c / 3)).is_multiple_of(2),
        5 => ((r * c) % 2) + ((r * c) % 3) == 0,
        6 => ((((r * c) % 2) + ((r * c) % 3)) % 2) == 0,
        7 => ((((r + c) % 2) + ((r * c) % 3)) % 2) == 0,
        _ => false,
    }
}

pub(super) fn apply_mask(mask: u16, size: usize, function: &[bool], modules: &mut [bool]) {
    for r in 0..size {
        for c in 0..size {
            let idx = r * size + c;
            if !function[idx] && mask_condition(mask, r, c) {
                modules[idx] = !modules[idx];
            }
        }
    }
}

pub(super) fn format_bits(ec_format_bits: u16, mask: u16) -> u16 {
    let data = (ec_format_bits << 3) | (mask & 0b111);
    let mut rem = data << 10;
    for bit in (10..15).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= 0x537 << (bit - 10);
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

pub(super) fn write_format_bits(ec_format_bits: u16, mask: u16, size: usize, modules: &mut [bool]) {
    let bits = format_bits(ec_format_bits, mask);
    let bit = |i: usize| ((bits >> (14 - i)) & 1) != 0;
    // Copy 1 around top-left finder (bits 14..=0).
    for i in 0..6 {
        modules[8 * size + i] = bit(i);
    }
    modules[8 * size + 7] = bit(6);
    modules[8 * size + 8] = bit(7);
    modules[7 * size + 8] = bit(8);
    for i in 9..15 {
        modules[(14 - i) * size + 8] = bit(i);
    }
    // Copy 2 along bottom-left (bits 14..=8) and top-right (bits 7..=0).
    for i in 0..7 {
        modules[(size - 1 - i) * size + 8] = bit(i);
    }
    for i in 7..15 {
        modules[8 * size + (size - 15 + i)] = bit(i);
    }
}

pub(super) fn version_bits(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    for bit in (12..18).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= 0x1F25 << (bit - 12);
        }
    }
    (data << 12) | rem
}

pub(super) fn write_version_bits(version: u8, size: usize, modules: &mut [bool]) {
    let bits = version_bits(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[a * size + b] = dark;
        modules[b * size + a] = dark;
    }
}

pub(super) fn penalty_score(size: usize, modules: &[bool]) -> u32 {
    let mut penalty = 0u32;
    let at = |r: usize, c: usize| modules[r * size + c];

    // N1: adjacent same-color runs of length >= 5 (rows & columns).
    for r in 0..size {
        let mut run = 1u32;
        for c in 1..size {
            if at(r, c) == at(r, c - 1) {
                run += 1;
                if run == 5 {
                    penalty += 3;
                } else if run > 5 {
                    penalty += 1;
                }
            } else {
                run = 1;
            }
        }
    }
    for c in 0..size {
        let mut run = 1u32;
        for r in 1..size {
            if at(r, c) == at(r - 1, c) {
                run += 1;
                if run == 5 {
                    penalty += 3;
                } else if run > 5 {
                    penalty += 1;
                }
            } else {
                run = 1;
            }
        }
    }

    // N2: 2x2 blocks of identical color.
    for r in 0..size - 1 {
        for c in 0..size - 1 {
            let v = at(r, c);
            if v == at(r, c + 1) && v == at(r + 1, c) && v == at(r + 1, c + 1) {
                penalty += 3;
            }
        }
    }

    // N3: finder-like 1:1:3:1:1 patterns preceded or followed by 4 light modules.
    const P1: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const P2: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    for r in 0..size {
        for c in 0..=size - 11 {
            let mut m1 = true;
            let mut m2 = true;
            for k in 0..11 {
                let v = at(r, c + k);
                m1 &= v == P1[k];
                m2 &= v == P2[k];
            }
            if m1 || m2 {
                penalty += 40;
            }
        }
    }
    for c in 0..size {
        for r in 0..=size - 11 {
            let mut m1 = true;
            let mut m2 = true;
            for k in 0..11 {
                let v = at(r + k, c);
                m1 &= v == P1[k];
                m2 &= v == P2[k];
            }
            if m1 || m2 {
                penalty += 40;
            }
        }
    }

    // N4: dark module ratio deviation from 50%.
    let dark = modules.iter().filter(|&&m| m).count();
    let total = modules.len();
    let percent = (dark * 100) / total;
    let diff = percent.abs_diff(50) / 5;
    penalty + (diff as u32) * 10
}
