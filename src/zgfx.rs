//! Compression of graphics commands (MS-RDPEGFX 3.1.9.1). The one of IronRDP
//! takes about 300 ns a byte, more than a fast line needs to send it.

/// How far back a match may start. The client keeps 2.5 MB.
const WINDOW: usize = 2_000_000;
/// The client gets at most this much in one piece.
const PIECE: usize = 65_535;
/// Places remembered for each hash of three bytes.
const WAYS: usize = 8;
const HASH_BITS: u32 = 15;
/// Good enough to stop looking.
const LONG: usize = 64;

/// Codes for single bytes, shortest first; all others are a 0 and the byte.
const LITERALS: [(u8, u32, u32); 25] = [
    (0x00, 0b11000, 5),
    (0x01, 0b11001, 5),
    (0x02, 0b11_0100, 6),
    (0x03, 0b11_0101, 6),
    (0xff, 0b11_0110, 6),
    (0x04, 0b110_1110, 7),
    (0x05, 0b110_1111, 7),
    (0x06, 0b111_0000, 7),
    (0x07, 0b111_0001, 7),
    (0x08, 0b111_0010, 7),
    (0x09, 0b111_0011, 7),
    (0x0a, 0b111_0100, 7),
    (0x0b, 0b111_0101, 7),
    (0x3a, 0b111_0110, 7),
    (0x3b, 0b111_0111, 7),
    (0x3c, 0b111_1000, 7),
    (0x3d, 0b111_1001, 7),
    (0x3e, 0b111_1010, 7),
    (0x3f, 0b111_1011, 7),
    (0x40, 0b111_1100, 7),
    (0x80, 0b111_1101, 7),
    (0x0c, 0b1111_1100, 8),
    (0x38, 0b1111_1101, 8),
    (0x39, 0b1111_1110, 8),
    (0x66, 0b1111_1111, 8),
];

/// Code, its length, the bits that follow and the first distance.
const DISTANCES: [(u32, u32, u32, usize); 10] = [
    (0b10001, 5, 5, 0),
    (0b10010, 5, 7, 32),
    (0b10011, 5, 9, 160),
    (0b10100, 5, 10, 672),
    (0b10101, 5, 12, 1_696),
    (0b10_1100, 6, 14, 5_792),
    (0b10_1101, 6, 15, 22_176),
    (0b101_1100, 7, 18, 54_944),
    (0b101_1101, 7, 20, 317_088),
    (0b1011_1100, 8, 20, 1_365_664),
];

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    /// At most 32 at once.
    fn put(&mut self, value: u32, count: u32) {
        self.held = self.held << count | u64::from(value);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            self.out.push((self.held >> self.count) as u8);
        }
    }

    /// The last byte says how many bits of the one before it mean nothing.
    fn finish(mut self) -> Vec<u8> {
        let unused = (8 - self.count % 8) % 8;
        self.put(0, unused);
        self.out.push(unused as u8);
        self.out
    }
}

pub struct Compressor {
    /// What the client has been sent, at least the last `WINDOW` bytes.
    past: Vec<u8>,
    /// Places in `past` plus one, newest first.
    places: Vec<[u32; WAYS]>,
    literals: [(u32, u32); 256],
}

impl Compressor {
    pub fn new() -> Self {
        let mut literals = std::array::from_fn(|byte| (byte as u32, 9));
        for (byte, code, length) in LITERALS {
            literals[usize::from(byte)] = (code, length);
        }
        Self {
            past: Vec::new(),
            places: vec![[0; WAYS]; 1 << HASH_BITS],
            literals,
        }
    }

    /// The message for `data`, compressed where `pack` says and it helps.
    pub fn wrap(&mut self, data: &[u8], pack: bool) -> Vec<u8> {
        const ONE: u8 = 0xe0;
        const SEVERAL: u8 = 0xe1;
        const PLAIN: u8 = 0x04;
        const PACKED: u8 = 0x24;
        let mut pieces = data.chunks(PIECE).map(|piece| {
            let start = self.remember(piece);
            let packed = pack.then(|| self.compress(start));
            match packed.filter(|p| p.len() < piece.len()) {
                Some(packed) => [&[PACKED][..], &packed].concat(),
                None => [&[PLAIN][..], piece].concat(),
            }
        });
        if data.len() <= PIECE {
            return [&[ONE][..], &pieces.next().unwrap_or(vec![PLAIN])].concat();
        }
        let mut out = vec![SEVERAL];
        out.extend((data.len().div_ceil(PIECE) as u16).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        for piece in pieces {
            out.extend((piece.len() as u32).to_le_bytes());
            out.extend(piece);
        }
        out
    }

    /// Add to what the client has. Returns where it starts.
    fn remember(&mut self, piece: &[u8]) -> usize {
        if self.past.len() > 2 * WINDOW {
            let gone = self.past.len() - WINDOW;
            self.past.drain(..gone);
            for place in self.places.iter_mut().flatten() {
                *place = place.saturating_sub(gone as u32);
            }
        }
        self.past.extend(piece);
        self.past.len() - piece.len()
    }

    fn compress(&mut self, start: usize) -> Vec<u8> {
        let end = self.past.len();
        let mut bits = Bits::default();
        let (mut at, mut missed) = (start, 0);
        while at < end {
            if let Some((length, distance)) = self.find(at, end) {
                let (code, size, extra, base) = near(distance);
                bits.put(code, size);
                bits.put((distance - base) as u32, extra);
                if length == 3 {
                    bits.put(0, 1);
                } else {
                    let size = length.ilog2();
                    // All ones but the last.
                    bits.put((1 << size) - 2, size);
                    bits.put((length - (1 << size)) as u32, size);
                }
                let step = if length > 256 { 4 } else { 1 };
                for place in (at + 1..at + length).step_by(step) {
                    self.note(place, end);
                }
                (at, missed) = (at + length, 0);
                continue;
            }
            // In data that does not repeat there is less and less looking.
            missed += 1;
            for _ in 0..=(missed / 64).min(8) {
                if at < end {
                    let (code, size) = self.literals[usize::from(self.past[at])];
                    bits.put(code, size);
                    at += 1;
                }
            }
        }
        bits.finish()
    }

    fn hash(&self, at: usize) -> usize {
        let three = &self.past[at..at + 3];
        let value = u32::from_le_bytes([three[0], three[1], three[2], 0]);
        (value.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
    }

    fn note(&mut self, at: usize, end: usize) {
        if at + 3 <= end {
            let hash = self.hash(at);
            let places = &mut self.places[hash];
            places.copy_within(..WAYS - 1, 1);
            places[0] = at as u32 + 1;
        }
    }

    /// The match that saves most, as length and distance.
    fn find(&mut self, at: usize, end: usize) -> Option<(usize, usize)> {
        if at + 3 > end {
            return None;
        }
        let mut best = None;
        let (mut saved, mut longest) = (0, 2);
        for place in self.places[self.hash(at)] {
            let Some(place) = (place as usize).checked_sub(1) else {
                break;
            };
            let distance = at - place;
            if distance > WINDOW {
                break;
            }
            // Never into itself: some clients may not expect that.
            let most = (end - at).min(distance);
            if most <= longest || self.past[place + longest] != self.past[at + longest] {
                continue;
            }
            let (old, new) = (&self.past[place..place + most], &self.past[at..at + most]);
            let length = old.iter().zip(new).take_while(|(a, b)| a == b).count();
            if length <= longest {
                continue;
            }
            longest = length;
            let (_, size, extra, _) = near(distance);
            let gain = length as i32 * 8 - (size + extra + 2 * length.ilog2()) as i32;
            if gain > saved {
                (saved, best) = (gain, Some((length, distance)));
            }
            if length >= LONG {
                break;
            }
        }
        self.note(at, end);
        best
    }
}

fn near(distance: usize) -> (u32, u32, u32, usize) {
    let far = DISTANCES.partition_point(|d| d.3 <= distance);
    DISTANCES[far - 1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_graphics::zgfx::{CompressionMode, Decompressor, compress_and_wrap_egfx};

    #[test]
    fn the_client_gets_the_same_bytes() {
        let mut seed = 7u32;
        let mut random = |most: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as usize % most
        };
        let (mut ours, mut client) = (Compressor::new(), Decompressor::new());
        let mut sent: Vec<u8> = Vec::new();
        // More than is kept, in pieces of all sizes, some of them repeated.
        while sent.len() < 7_000_000 {
            let most = [20, 3000, 200_000][random(3)];
            let length = random(most);
            let data: Vec<u8> = match random(4) {
                0 => (0..length).map(|_| random(256) as u8).collect(),
                1 => (0..length).map(|i| (i % 7 * random(3)) as u8).collect(),
                2 => vec![random(256) as u8; length],
                _ => {
                    let back = random(sent.len().min(2_400_000) + 1);
                    let from = sent.len() - back;
                    sent[from..(from + length).min(sent.len())].to_vec()
                }
            };
            let mut got = Vec::new();
            let message = ours.wrap(&data, random(5) > 0);
            client.decompress(&message, &mut got).unwrap();
            assert!(got == data);
            sent.extend(data);
        }
    }

    #[test]
    fn it_is_as_small_as_the_one_of_ironrdp() {
        // Something like lines of text, and planes of something like a photo.
        let mut seed = 1u32;
        let mut random = move |most: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % most
        };
        let words: Vec<Vec<u8>> = (0..60)
            .map(|_| (0..90).map(|_| random(200) as u8).collect())
            .collect();
        let text: Vec<u8> = (0..4000)
            .flat_map(|_| words[random(60) as usize].clone())
            .collect();
        let photo: Vec<u8> = (0..300_000).map(|_| random(12) as u8).collect();
        for data in [text, photo] {
            let start = std::time::Instant::now();
            let mut old = ironrdp_graphics::zgfx::Compressor::new();
            let mut before = 0;
            for part in data.chunks(20_000) {
                before += compress_and_wrap_egfx(part, &mut old, CompressionMode::Auto)
                    .unwrap()
                    .len();
            }
            let old = start.elapsed();
            let start = std::time::Instant::now();
            let mut new = Compressor::new();
            let after: usize = data.chunks(20_000).map(|p| new.wrap(p, true).len()).sum();
            println!(
                "{} bytes: {before} in {old:?}, now {after} in {:?}",
                data.len(),
                start.elapsed()
            );
            assert!(after <= before + before / 20);
        }
    }
}
