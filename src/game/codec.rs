//! The video formats, and what stands in an encoder's data.

/// The numbers are the bits in the viewer's question.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Codec {
    #[default]
    H264 = 1,
    Hevc = 2,
    Av1 = 4,
}

impl Codec {
    /// The first that both sides have is taken.
    pub const ALL: [Self; 3] = [Self::Hevc, Self::Av1, Self::H264];

    pub fn of(bit: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|codec| *codec as u8 == bit)
    }

    pub fn is_in(self, formats: u8) -> bool {
        formats & self as u8 != 0
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
}

/// About one picture's data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contents {
    /// It stands alone.
    pub key: bool,
    /// Size and settings for the decoder are there.
    pub settings: bool,
}

pub fn contents(codec: Codec, data: &[u8]) -> Contents {
    if codec == Codec::Av1 {
        return av1(data).unwrap_or_default();
    }
    let mut found = Contents::default();
    for at in 3..data.len() {
        if data[at - 3..at] != [0, 0, 1] {
            continue;
        }
        let (kind, picture) = match codec {
            Codec::Hevc => (data[at] >> 1 & 0x3f, 0..=31),
            _ => (data[at] & 0x1f, 1..=5),
        };
        let (key, settings) = match codec {
            Codec::Hevc => (16..=21, 33),
            _ => (5..=5, 7),
        };
        found.settings |= kind == settings;
        if picture.contains(&kind) {
            found.key = key.contains(&kind);
            break;
        }
    }
    found
}

/// None: the data ends too early.
fn av1(mut data: &[u8]) -> Option<Contents> {
    let mut found = Contents::default();
    while let [first, rest @ ..] = data {
        // An extra byte, and the length in groups of seven bits.
        let mut rest = rest.get(usize::from(first >> 2 & 1)..)?;
        let mut length = rest.len();
        if first & 2 != 0 {
            length = 0;
            for group in 0..8 {
                let (byte, after) = rest.split_first()?;
                rest = after;
                length |= usize::from(byte & 0x7f) << (7 * group);
                if byte & 0x80 == 0 {
                    break;
                }
            }
        }
        match first >> 3 & 15 {
            1 => found.settings = true,
            // A header, alone or with its picture: not one shown again, and kind 0.
            3 | 6 => {
                found.key = rest.first()? & 0xe0 == 0;
                return Some(found);
            }
            _ => {}
        }
        data = rest.get(length..)?;
    }
    Some(found)
}

#[test]
fn key_pictures_are_found_in_every_format() {
    let is = |codec, data: &[u8]| {
        let found = contents(codec, data);
        (found.key, found.settings)
    };
    let h264 = |kind| [0, 0, 0, 1, kind, 9, 9];
    assert_eq!(
        is(Codec::H264, &[h264(0x67), h264(0x68), h264(0x65)].concat()),
        (true, true)
    );
    assert_eq!(is(Codec::H264, &h264(0x65)), (true, false));
    assert_eq!(is(Codec::H264, &h264(0x41)), (false, false));
    let hevc = |kind: u8| [0, 0, 1, kind << 1, 1, 9];
    assert_eq!(
        is(
            Codec::Hevc,
            &[hevc(32), hevc(33), hevc(34), hevc(20)].concat()
        ),
        (true, true)
    );
    assert_eq!(is(Codec::Hevc, &hevc(1)), (false, false));
    // Divider, settings, key picture; divider, other picture. The last one lies
    // about its length.
    assert_eq!(
        is(Codec::Av1, &[0x12, 0, 0x0a, 2, 9, 9, 0x32, 2, 0x10, 9]),
        (true, true)
    );
    assert_eq!(is(Codec::Av1, &[0x12, 0, 0x32, 2, 0x30, 9]), (false, false));
    assert_eq!(is(Codec::Av1, &[0x12, 0xff]), (false, false));
}
