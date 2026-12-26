//! Whether game mode goes on or off by itself: on when a program fills the screen
//! of the other computer, off some time after. What the person chose goes first.

/// So many answers in a row without a full screen, one a second, end it. Videos
/// and games leave the full screen for a moment when something else opens.
const QUIET: u8 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Off,
    /// By itself.
    Itself,
    /// By the person, who alone ends it.
    Chosen,
    /// Ended by the person or by a failure: not again before the screen is free.
    Refused,
}

#[derive(Default)]
pub struct Auto {
    mode: Mode,
    quiet: u8,
}

impl Auto {
    /// The other computer's answer. Returns what to switch to, if anything.
    pub fn heard(&mut self, full: bool) -> Option<bool> {
        self.quiet = if full { 0 } else { self.quiet + 1 };
        let quiet = self.quiet == QUIET;
        if quiet {
            self.quiet = 0;
        }
        match self.mode {
            Mode::Off if full => {
                self.mode = Mode::Itself;
                Some(true)
            }
            Mode::Itself if quiet => {
                self.mode = Mode::Off;
                Some(false)
            }
            Mode::Refused if quiet => {
                self.mode = Mode::Off;
                None
            }
            _ => None,
        }
    }

    pub fn chosen(&mut self, on: bool) {
        self.mode = if on { Mode::Chosen } else { Mode::Refused };
        self.quiet = 0;
    }

    /// It did not start, or broke down.
    pub fn failed(&mut self) {
        self.chosen(false);
    }
}

#[test]
fn on_with_a_full_screen_and_off_after_it() {
    let mut auto = Auto::default();
    let mut hear = |list: &[bool]| {
        list.iter()
            .filter_map(|&f| auto.heard(f))
            .collect::<Vec<_>>()
    };
    assert!(hear(&[false, false, false, false]).is_empty());
    assert_eq!(hear(&[true, true, false, false, true]), [true]);
    assert_eq!(hear(&[false, false, false, false]), [false]);
    assert_eq!(hear(&[true]), [true]);
}

#[test]
fn the_person_goes_first() {
    let mut auto = Auto::default();
    auto.chosen(true);
    assert!((0..9).all(|_| auto.heard(false).is_none()));
    // Off stays off for this game, and the next one starts it again.
    auto.chosen(false);
    assert!((0..9).all(|_| auto.heard(true).is_none()));
    assert!((0..3).all(|_| auto.heard(false).is_none()));
    assert_eq!(auto.heard(true), Some(true));
    auto.failed();
    assert_eq!(auto.heard(true), None);
}
