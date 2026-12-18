//! Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, versions 1–10, EC M with L fallback)
//! for Remote Control pairing URLs. Zero external dependencies.

mod codewords;
mod mask;
mod matrix;
#[cfg(test)]
mod tests;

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
    let data_codewords = codewords::build_data_codewords(bytes, spec);
    let interleaved = codewords::interleave_with_ec(&data_codewords, spec);

    let side = spec.side();
    let mut base = vec![false; side * side];
    let mut function = vec![false; side * side];
    matrix::place_function_patterns(spec, &mut base, &mut function);
    matrix::place_data_bits(&interleaved, side, &function, &mut base);

    let mut best_modules = Vec::new();
    let mut best_penalty = u32::MAX;
    for mask in 0..8u16 {
        let mut candidate = base.clone();
        mask::apply_mask(mask, side, &function, &mut candidate);
        mask::write_format_bits(spec.ec_format_bits, mask, side, &mut candidate);
        if spec.version >= 7 {
            mask::write_version_bits(spec.version, side, &mut candidate);
        }
        let penalty = mask::penalty_score(side, &candidate);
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
