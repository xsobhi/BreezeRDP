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
