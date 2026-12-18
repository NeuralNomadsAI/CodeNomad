//! Byte-mode codeword packing, GF(256) Reed-Solomon error correction, and block interleaving.

use super::VersionSpec;

pub(super) fn build_data_codewords(bytes: &[u8], spec: VersionSpec) -> Vec<u8> {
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

pub(super) fn push_bits(out: &mut Vec<bool>, value: u32, count: usize) {
    for shift in (0..count).rev() {
        out.push(((value >> shift) & 1) != 0);
    }
}

pub(super) fn interleave_with_ec(data: &[u8], spec: VersionSpec) -> Vec<u8> {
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

pub(super) fn gf_mul(mut a: u8, mut b: u8) -> u8 {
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

pub(super) fn rs_generator(degree: usize) -> Vec<u8> {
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

pub(super) fn rs_remainder(data: &[u8], generator: &[u8]) -> Vec<u8> {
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
