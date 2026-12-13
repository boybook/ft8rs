//! FT8 message tone generation.
//!
//! Source mapping:
//! - `wsjtx/lib/ft8/genft8.f90`

use crate::decode::encode174_91::encode174_91;

const ICOS7: [usize; 7] = [3, 1, 4, 0, 6, 5, 2];
const GRAY_MAP: [u8; 8] = [0, 1, 3, 2, 5, 6, 4, 7];

/// The systematic payload is in the first 26 data tones. Reject synthetic
/// or missing tone arrays before using a decode as callsign evidence.
pub(crate) fn verified_payload(tones: &[i32; 79]) -> Option<[u8; 77]> {
    let mut bits = [0; 77];
    for (chunk, &tone) in bits.chunks_mut(3).zip(&tones[7..]) {
        let value = GRAY_MAP.iter().position(|&v| i32::from(v) == tone)?;
        for (i, bit) in chunk.iter_mut().enumerate() {
            *bit = ((value >> (2 - i)) & 1) as u8;
        }
    }
    (get_ft8_tones_from_77bits(&bits) == *tones).then_some(bits)
}

#[allow(dead_code)]
pub(crate) fn get_ft8_tones_from_77bits(msgbits: &[u8]) -> [i32; 79] {
    let codeword = encode174_91(msgbits);
    get_ft8_tones_from_codeword(&codeword)
}

pub(crate) fn get_ft8_tones_from_codeword(codeword: &[u8]) -> [i32; 79] {
    let mut itone = [0i32; 79];
    for i in 0..7 {
        itone[i] = ICOS7[i] as i32;
        itone[36 + i] = ICOS7[i] as i32;
        itone[72 + i] = ICOS7[i] as i32;
    }
    let mut k = 7;
    for j in 1..=58 {
        let i = (j - 1) * 3;
        if j == 30 {
            k += 7;
        }
        let indx =
            (codeword[i] as usize) * 4 + (codeword[i + 1] as usize) * 2 + codeword[i + 2] as usize;
        itone[k] = GRAY_MAP[indx] as i32;
        k += 1;
    }
    itone
}
