//! IMA ADPCM as Windows lays it out (DVI_ADPCM), to 16 bit samples.

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// Each block: per channel a first sample and step, then four bytes (eight
/// samples) per channel in turn. Anything cut off is dropped.
pub fn decode(data: &[u8], block: usize, channels: usize) -> Vec<i16> {
    let mut out = Vec::new();
    if !(1..=2).contains(&channels) || block <= 4 * channels {
        return out;
    }
    for block in data.chunks(block).filter(|b| b.len() > 4 * channels) {
        let (heads, codes) = block.split_at(4 * channels);
        let mut now = [0; 2];
        let mut index = [0; 2];
        for (c, head) in heads.chunks_exact(4).enumerate() {
            now[c] = i32::from(i16::from_le_bytes([head[0], head[1]]));
            index[c] = usize::from(head[2]).min(88);
            out.push(now[c] as i16);
        }
        for group in codes.chunks_exact(4 * channels) {
            let at = out.len();
            out.resize(at + 8 * channels, 0);
            for (c, bytes) in group.chunks_exact(4).enumerate() {
                let codes = bytes.iter().flat_map(|b| [b & 15, b >> 4]);
                for (i, code) in codes.enumerate() {
                    let step = STEPS[index[c]];
                    let mut change = step >> 3;
                    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
                        if code & bit != 0 {
                            change += part;
                        }
                    }
                    if code & 8 != 0 {
                        change = -change;
                    }
                    now[c] = (now[c] + change).clamp(i16::MIN.into(), i16::MAX.into());
                    index[c] = match code & 7 {
                        0..4 => index[c].saturating_sub(1),
                        large => (index[c] + usize::from(large - 3) * 2).min(88),
                    };
                    out[at + i * channels + c] = now[c] as i16;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_decodes_as_ffmpeg_does() {
        // One stereo block and its samples, both from ffmpeg.
        let block = [
            0, 0, 0, 0, 0, 0, 0, 0, 119, 119, 255, 255, 119, 119, 119, 39, 54, 146, 235, 138, 203,
            172, 155, 10, 50, 21, 184, 188, 48, 68, 52, 35,
        ];
        let expected: [i32; 50] = [
            0, 0, 13, 13, 43, 43, 106, 106, 242, 242, -52, 536, -683, 1167, -2040, 2524, -4950,
            3494, 456, 2260, 5613, 818, 8961, -928, 7135, -2101, 3261, -3594, -3281, -4176, -7738,
            -5057, -8548, -4897, -4865, -4752, -177, -3825, 6520, -2742, 9194, -1431, 8384, 156,
            3227, 1649, -2800, 3007, -8473, 3888,
        ];
        // ffmpeg rounds each step differently from the IMA rule, by a few units.
        let got = decode(&block, 32, 2);
        assert_eq!(got.len(), expected.len());
        let close = |(a, b): (&i16, &i32)| (i32::from(*a) - b).abs() <= 8;
        assert!(got.iter().zip(&expected).all(close), "{got:?}");
        assert!(decode(&block[..8], 32, 2).is_empty());
        assert!(decode(&block, 4, 2).is_empty());
    }
}
