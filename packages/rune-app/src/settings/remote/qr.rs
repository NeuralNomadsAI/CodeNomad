//! Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, versions 1–10, EC M with L fallback)
//! for Remote Control pairing URLs. Zero external dependencies.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct QrMatrix {
    pub(super) side: usize,
    pub(super) modules: Vec<bool>,
}

#[derive(Clone, Copy)]
struct VersionSpec {
    version: u8,
    ec_format_bits: u16, // 0b00 = M, 0b01 = L
    total_data_codewords: usize,
    ec_codewords_per_block: usize,
    group1_blocks: usize,
    group1_data: usize,
    group2_blocks: usize,
    group2_data: usize,
}

impl VersionSpec {
    const fn side(self) -> usize {
        self.version as usize * 4 + 17
    }

    const fn char_count_bits(self) -> usize {
        if self.version <= 9 { 8 } else { 16 }
    }

    const fn byte_capacity(self) -> usize {
        // 4-bit mode indicator + char_count_bits header; remaining bits hold payload bytes.
        (self.total_data_codewords * 8 - 4 - self.char_count_bits()) / 8
    }
}

/// ISO/IEC 18004 Table 9: Versions 1–10 EC Level M (15% recovery), plus V10 EC Level L fallback
/// for unusually long direct HTTPS pairing URLs (up to 271 bytes).
const SPECS: &[VersionSpec] = &[
    VersionSpec {
        version: 1,
        ec_format_bits: 0b00,
        total_data_codewords: 16,
        ec_codewords_per_block: 10,
        group1_blocks: 1,
        group1_data: 16,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 2,
        ec_format_bits: 0b00,
        total_data_codewords: 28,
        ec_codewords_per_block: 16,
        group1_blocks: 1,
        group1_data: 28,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 3,
        ec_format_bits: 0b00,
        total_data_codewords: 44,
        ec_codewords_per_block: 26,
        group1_blocks: 1,
        group1_data: 44,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 4,
        ec_format_bits: 0b00,
        total_data_codewords: 64,
        ec_codewords_per_block: 18,
        group1_blocks: 2,
        group1_data: 32,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 5,
        ec_format_bits: 0b00,
        total_data_codewords: 86,
        ec_codewords_per_block: 24,
        group1_blocks: 2,
        group1_data: 43,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 6,
        ec_format_bits: 0b00,
        total_data_codewords: 108,
        ec_codewords_per_block: 16,
        group1_blocks: 4,
        group1_data: 27,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 7,
        ec_format_bits: 0b00,
        total_data_codewords: 124,
        ec_codewords_per_block: 18,
        group1_blocks: 4,
        group1_data: 31,
        group2_blocks: 0,
        group2_data: 0,
    },
    VersionSpec {
        version: 8,
        ec_format_bits: 0b00,
        total_data_codewords: 154,
        ec_codewords_per_block: 22,
        group1_blocks: 2,
        group1_data: 38,
        group2_blocks: 2,
        group2_data: 39,
    },
    VersionSpec {
        version: 9,
        ec_format_bits: 0b00,
        total_data_codewords: 182,
        ec_codewords_per_block: 22,
        group1_blocks: 3,
        group1_data: 36,
        group2_blocks: 2,
        group2_data: 37,
    },
    VersionSpec {
        version: 10,
        ec_format_bits: 0b00,
        total_data_codewords: 216,
        ec_codewords_per_block: 26,
        group1_blocks: 4,
        group1_data: 43,
        group2_blocks: 1,
        group2_data: 44,
    },
    VersionSpec {
        version: 10,
        ec_format_bits: 0b01,
        total_data_codewords: 274,
        ec_codewords_per_block: 18,
        group1_blocks: 2,
        group1_data: 68,
        group2_blocks: 2,
        group2_data: 69,
    },
];

pub(super) fn encode(text: &str) -> Option<QrMatrix> {
    let bytes = text.as_bytes();
    let spec = *SPECS.iter().find(|s| bytes.len() <= s.byte_capacity())?;
    let data_codewords = build_data_codewords(bytes, spec);
    let interleaved = interleave_with_ec(&data_codewords, spec);

    let side = spec.side();
    let mut base = vec![false; side * side];
    let mut function = vec![false; side * side];
    place_function_patterns(spec, &mut base, &mut function);
    place_data_bits(&interleaved, side, &function, &mut base);

    let mut best_modules = Vec::new();
    let mut best_penalty = u32::MAX;
    for mask in 0..8u16 {
        let mut candidate = base.clone();
        apply_mask(mask, side, &function, &mut candidate);
        write_format_bits(spec.ec_format_bits, mask, side, &mut candidate);
        if spec.version >= 7 {
            write_version_bits(spec.version, side, &mut candidate);
        }
        let penalty = penalty_score(side, &candidate);
        if penalty < best_penalty {
            best_penalty = penalty;
            best_modules = candidate;
        }
    }
    Some(QrMatrix {
        side,
        modules: best_modules,
    })
}

fn build_data_codewords(bytes: &[u8], spec: VersionSpec) -> Vec<u8> {
    let mut bits = Vec::with_capacity(spec.total_data_codewords * 8);
    push_bits(&mut bits, 0b0100, 4); // Byte mode
    push_bits(&mut bits, bytes.len() as u32, spec.char_count_bits());
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }
    let capacity_bits = spec.total_data_codewords * 8;
    let terminator = (capacity_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, terminator);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(spec.total_data_codewords);
    for chunk in bits.as_chunks::<8>().0 {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }
    let pad = [0xECu8, 0x11u8];
    let mut pad_index = 0;
    while codewords.len() < spec.total_data_codewords {
        codewords.push(pad[pad_index]);
        pad_index ^= 1;
    }
    codewords
}

fn push_bits(out: &mut Vec<bool>, value: u32, count: usize) {
    for shift in (0..count).rev() {
        out.push(((value >> shift) & 1) != 0);
    }
}

fn interleave_with_ec(data: &[u8], spec: VersionSpec) -> Vec<u8> {
    let total_blocks = spec.group1_blocks + spec.group2_blocks;
    let mut data_blocks = Vec::with_capacity(total_blocks);
    let mut ec_blocks = Vec::with_capacity(total_blocks);
    let generator = rs_generator(spec.ec_codewords_per_block);

    let mut offset = 0;
    for _ in 0..spec.group1_blocks {
        let block = &data[offset..offset + spec.group1_data];
        offset += spec.group1_data;
        data_blocks.push(block);
        ec_blocks.push(rs_remainder(block, &generator));
    }
    for _ in 0..spec.group2_blocks {
        let block = &data[offset..offset + spec.group2_data];
        offset += spec.group2_data;
        data_blocks.push(block);
        ec_blocks.push(rs_remainder(block, &generator));
    }

    let max_data = spec.group1_data.max(spec.group2_data);
    let mut out =
        Vec::with_capacity(spec.total_data_codewords + total_blocks * spec.ec_codewords_per_block);
    for i in 0..max_data {
        for block in &data_blocks {
            if let Some(&b) = block.get(i) {
                out.push(b);
            }
        }
    }
    for i in 0..spec.ec_codewords_per_block {
        for ec in &ec_blocks {
            out.push(ec[i]);
        }
    }
    out
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut acc = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            acc ^= a;
        }
        let carry = (a & 0x80) != 0;
        a <<= 1;
        if carry {
            a ^= 0x1D; // x^8 + x^4 + x^3 + x^2 + 1 (0x11D)
        }
        b >>= 1;
    }
    acc
}

fn rs_generator(degree: usize) -> Vec<u8> {
    // Returns coefficients [c_0, ..., c_{degree-1}] of prod_{i=0..degree} (x - alpha^i)
    // omitting the leading monic x^degree term.
    let mut coeffs = vec![0u8; degree];
    coeffs[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            coeffs[j] = gf_mul(coeffs[j], root);
            if j + 1 < degree {
                coeffs[j] ^= coeffs[j + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    coeffs
}

fn rs_remainder(data: &[u8], generator: &[u8]) -> Vec<u8> {
    let mut rem = vec![0u8; generator.len()];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.rotate_left(1);
        *rem.last_mut().unwrap() = 0;
        for (slot, &coeff) in rem.iter_mut().zip(generator) {
            *slot ^= gf_mul(coeff, factor);
        }
    }
    rem
}

fn set_fn(
    size: usize,
    r: usize,
    c: usize,
    dark: bool,
    modules: &mut [bool],
    function: &mut [bool],
) {
    let idx = r * size + c;
    modules[idx] = dark;
    function[idx] = true;
}

fn place_finder(size: usize, top: isize, left: isize, modules: &mut [bool], function: &mut [bool]) {
    for dr in -1..=7 {
        for dc in -1..=7 {
            let r = top + dr;
            let c = left + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let dist = (dr - 3).abs().max((dc - 3).abs());
            let dark = (0..=6).contains(&dr) && (0..=6).contains(&dc) && (dist != 2 && dist <= 3);
            set_fn(size, r as usize, c as usize, dark, modules, function);
        }
    }
}

fn alignment_centers(version: u8) -> Vec<usize> {
    let size = version as usize * 4 + 17;
    match version {
        1 => Vec::new(),
        2..=6 => vec![6, size - 7],
        7..=10 => vec![6, 6 + (size - 13) / 2, size - 7],
        _ => Vec::new(),
    }
}

fn place_function_patterns(spec: VersionSpec, modules: &mut [bool], function: &mut [bool]) {
    let size = spec.side();
    // Timing patterns (placed first so finder/alignment override intersections cleanly).
    for i in 0..size {
        let dark = i % 2 == 0;
        set_fn(size, 6, i, dark, modules, function);
        set_fn(size, i, 6, dark, modules, function);
    }

    // Finder patterns + white separators.
    place_finder(size, 0, 0, modules, function);
    place_finder(size, 0, (size - 7) as isize, modules, function);
    place_finder(size, (size - 7) as isize, 0, modules, function);

    // Alignment patterns (skipping corners occupied by the 3 finders).
    let centers = alignment_centers(spec.version);
    for (ri, &cr) in centers.iter().enumerate() {
        for (ci, &cc) in centers.iter().enumerate() {
            let last = centers.len() - 1;
            if (ri == 0 && ci == 0) || (ri == 0 && ci == last) || (ri == last && ci == 0) {
                continue;
            }
            for dr in -2..=2isize {
                for dc in -2..=2isize {
                    let dark = dr.abs().max(dc.abs()) != 1;
                    set_fn(
                        size,
                        (cr as isize + dr) as usize,
                        (cc as isize + dc) as usize,
                        dark,
                        modules,
                        function,
                    );
                }
            }
        }
    }

    // Reserve format information areas + fixed dark module.
    for i in 0..=8 {
        if i != 6 {
            set_fn(size, 8, i, false, modules, function);
            set_fn(size, i, 8, false, modules, function);
        }
    }
    for i in 0..8 {
        set_fn(size, 8, size - 1 - i, false, modules, function);
        set_fn(size, size - 1 - i, 8, false, modules, function);
    }
    set_fn(size, size - 8, 8, true, modules, function);

    // Reserve version information blocks for V7+.
    if spec.version >= 7 {
        for i in 0..18 {
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_fn(size, a, b, false, modules, function);
            set_fn(size, b, a, false, modules, function);
        }
    }
}

fn place_data_bits(codewords: &[u8], size: usize, function: &[bool], modules: &mut [bool]) {
    let mut bit_index = 0usize;
    let total_bits = codewords.len() * 8;
    let mut col = size as isize - 1;
    let mut upward = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                let idx = r * size + c;
                if function[idx] {
                    continue;
                }
                let dark = if bit_index < total_bits {
                    let byte = codewords[bit_index / 8];
                    ((byte >> (7 - (bit_index % 8))) & 1) != 0
                } else {
                    false
                };
                modules[idx] = dark;
                bit_index += 1;
            }
        }
        upward = !upward;
        col -= 2;
    }
}

fn mask_condition(mask: u16, r: usize, c: usize) -> bool {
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

fn apply_mask(mask: u16, size: usize, function: &[bool], modules: &mut [bool]) {
    for r in 0..size {
        for c in 0..size {
            let idx = r * size + c;
            if !function[idx] && mask_condition(mask, r, c) {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn format_bits(ec_format_bits: u16, mask: u16) -> u16 {
    let data = (ec_format_bits << 3) | (mask & 0b111);
    let mut rem = data << 10;
    for bit in (10..15).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= 0x537 << (bit - 10);
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn write_format_bits(ec_format_bits: u16, mask: u16, size: usize, modules: &mut [bool]) {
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

fn version_bits(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    for bit in (12..18).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= 0x1F25 << (bit - 12);
        }
    }
    (data << 12) | rem
}

fn write_version_bits(version: u8, size: usize, modules: &mut [bool]) {
    let bits = version_bits(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[a * size + b] = dark;
        modules[b * size + a] = dark;
    }
}

fn penalty_score(size: usize, modules: &[bool]) -> u32 {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent QR matrix verifier: reads back format/version info, unmasks data bits,
    /// de-interleaves blocks, checks every GF(256) Reed-Solomon syndrome == 0, and decodes the
    /// exact UTF-8 payload.
    fn decode_and_verify(qr: &QrMatrix) -> String {
        let size = qr.side;
        let version = ((size - 17) / 4) as u8;
        let at = |r: usize, c: usize| qr.modules[r * size + c];

        // Verify dark module and timing patterns.
        assert!(at(size - 8, 8), "fixed dark module missing");
        for i in 8..size - 8 {
            assert_eq!(at(6, i), i % 2 == 0, "row timing mismatch at {i}");
            assert_eq!(at(i, 6), i % 2 == 0, "col timing mismatch at {i}");
        }

        // Read both format copies and verify they agree.
        let mut copy1 = 0u16;
        for (idx, (r, c)) in [
            (8, 0),
            (8, 1),
            (8, 2),
            (8, 3),
            (8, 4),
            (8, 5),
            (8, 7),
            (8, 8),
            (7, 8),
            (5, 8),
            (4, 8),
            (3, 8),
            (2, 8),
            (1, 8),
            (0, 8),
        ]
        .into_iter()
        .enumerate()
        {
            if at(r, c) {
                copy1 |= 1 << (14 - idx);
            }
        }
        let mut copy2 = 0u16;
        for i in 0..7 {
            if at(size - 1 - i, 8) {
                copy2 |= 1 << (14 - i);
            }
        }
        for i in 7..15 {
            if at(8, size - 15 + i) {
                copy2 |= 1 << (14 - i);
            }
        }
        assert_eq!(copy1, copy2, "format info copies disagree");
        let unmasked_fmt = copy1 ^ 0x5412;
        let ec_format_bits = (unmasked_fmt >> 13) & 0b11;
        let mask = (unmasked_fmt >> 10) & 0b111;
        assert_eq!(
            copy1,
            format_bits(ec_format_bits, mask),
            "format BCH mismatch"
        );

        if version >= 7 {
            let mut v_bl = 0u32;
            let mut v_tr = 0u32;
            for i in 0..18 {
                let a = size - 11 + (i % 3);
                let b = i / 3;
                if at(a, b) {
                    v_bl |= 1 << i;
                }
                if at(b, a) {
                    v_tr |= 1 << i;
                }
            }
            assert_eq!(v_bl, v_tr, "version info copies disagree");
            assert_eq!(v_bl, version_bits(version), "version BCH mismatch");
        }

        let spec = *SPECS
            .iter()
            .find(|s| s.version == version && s.ec_format_bits == ec_format_bits)
            .expect("matching version spec");

        let mut dummy_modules = vec![false; size * size];
        let mut function = vec![false; size * size];
        place_function_patterns(spec, &mut dummy_modules, &mut function);

        // Extract and unmask data bits in standard zigzag order.
        let mut raw_bits = Vec::new();
        let mut col = size as isize - 1;
        let mut upward = true;
        while col > 0 {
            if col == 6 {
                col -= 1;
            }
            for step in 0..size {
                let r = if upward { size - 1 - step } else { step };
                for dx in 0..2 {
                    let c = (col - dx) as usize;
                    let idx = r * size + c;
                    if function[idx] {
                        continue;
                    }
                    let mut bit = qr.modules[idx];
                    if mask_condition(mask, r, c) {
                        bit = !bit;
                    }
                    raw_bits.push(bit);
                }
            }
            upward = !upward;
            col -= 2;
        }
        let total_blocks = spec.group1_blocks + spec.group2_blocks;
        let total_codewords =
            spec.total_data_codewords + total_blocks * spec.ec_codewords_per_block;
        assert!(raw_bits.len() >= total_codewords * 8);
        let codewords: Vec<u8> = raw_bits[..total_codewords * 8]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|chunk| chunk.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)))
            .collect();

        // De-interleave data and EC blocks, and verify RS syndrome == 0 for every block.
        let mut data_blocks: Vec<Vec<u8>> = (0..spec.group1_blocks)
            .map(|_| Vec::with_capacity(spec.group1_data))
            .chain((0..spec.group2_blocks).map(|_| Vec::with_capacity(spec.group2_data)))
            .collect();
        let max_data = spec.group1_data.max(spec.group2_data);
        let mut pos = 0;
        for i in 0..max_data {
            for (b_idx, block) in data_blocks.iter_mut().enumerate() {
                let limit = if b_idx < spec.group1_blocks {
                    spec.group1_data
                } else {
                    spec.group2_data
                };
                if i < limit {
                    block.push(codewords[pos]);
                    pos += 1;
                }
            }
        }
        let mut ec_blocks: Vec<Vec<u8>> = (0..total_blocks)
            .map(|_| Vec::with_capacity(spec.ec_codewords_per_block))
            .collect();
        for _ in 0..spec.ec_codewords_per_block {
            for ec in &mut ec_blocks {
                ec.push(codewords[pos]);
                pos += 1;
            }
        }
        let generator = rs_generator(spec.ec_codewords_per_block);
        for (data, ec) in data_blocks.iter().zip(&ec_blocks) {
            assert_eq!(rs_remainder(data, &generator), *ec, "RS EC mismatch");
            // Evaluating codeword polynomial at alpha^0 .. alpha^{k-1} must yield 0.
            let mut root = 1u8;
            for _ in 0..spec.ec_codewords_per_block {
                let mut eval = 0u8;
                for &b in data.iter().chain(ec.iter()) {
                    eval = gf_mul(eval, root) ^ b;
                }
                assert_eq!(eval, 0, "non-zero RS syndrome");
                root = gf_mul(root, 2);
            }
        }

        // Decode byte-mode payload from concatenated data blocks.
        let mut data_bits = Vec::new();
        for b in data_blocks.into_iter().flatten() {
            push_bits(&mut data_bits, b as u32, 8);
        }
        let read_u32 = |start: usize, len: usize| -> u32 {
            data_bits[start..start + len]
                .iter()
                .fold(0u32, |acc, &b| (acc << 1) | u32::from(b))
        };
        assert_eq!(read_u32(0, 4), 0b0100, "expected Byte mode");
        let count_bits = spec.char_count_bits();
        let len = read_u32(4, count_bits) as usize;
        let mut payload = Vec::with_capacity(len);
        for i in 0..len {
            payload.push(read_u32(4 + count_bits + i * 8, 8) as u8);
        }
        String::from_utf8(payload).expect("valid UTF-8 payload")
    }

    #[test]
    fn encodes_and_decodes_pairing_urls_across_versions() {
        assert_eq!(version_bits(7), 0x07C94);
        assert_eq!(format_bits(0b00, 0), 0x5412);
        let urls = [
            "https://cn.test/p",                                                    // V1-M
            "https://codenomad-a1b2c3d4.opentunnel.xyz/remote-pair?code=AB12-CD34", // V4/5-M
            "https://codenomad-0123456789abcdef0123456789abcdef.opentunnel.xyz/remote-pair?code=ABCD-EFGH-IJKL-MNOP&v=2&origin=direct", // V7-M (version info bits)
            &format!(
                "https://codenomad.example.test/remote-pair?code={}",
                "A".repeat(190)
            ), // V10-L fallback
        ];
        for url in urls {
            let qr = encode(url).unwrap_or_else(|| panic!("failed to encode {} bytes", url.len()));
            assert_eq!(qr.modules.len(), qr.side * qr.side);
            assert_eq!(decode_and_verify(&qr), url);
        }
    }
}
