use clap::ValueEnum;

#[derive(Debug, Copy, Clone, PartialEq, Eq, ValueEnum, Default)]
pub enum Profile {
    Slow,
    #[default]
    Balanced,
    Native,
}
impl Profile {
    pub fn width(self) -> u32 {
        match self {
            Self::Slow => 1024,
            Self::Balanced => 1600,
            Self::Native => 4096,
        }
    }
    pub fn fps(self) -> u32 {
        match self {
            Self::Slow => 12,
            Self::Balanced => 25,
            Self::Native => 45,
        }
    }
}

pub fn requested_size((ww, wh): (usize, usize), profile: Profile) -> Option<(u32, u32)> {
    if ww < 200 || wh < 200 {
        return None;
    }
    let edge = ww.max(wh);
    let limit = edge.min(profile.width() as usize);
    let w = (ww * limit / edge) as u32 & !3;
    let h = (wh * limit / edge) as u32 & !1;
    (w >= 200 && h >= 200).then_some((w, h))
}
