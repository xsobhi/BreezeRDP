//! What the person does in the viewer's window, in words for the host.
use super::word::Word;
use crate::viewer::{Event, viewport};
use ironrdp_input::MouseButton;

#[derive(Default)]
pub struct Press {
    /// The pointer is on the picture, not beside it.
    inside: bool,
}

/// Where in a side of `length` pixels, as a share up to 65535.
fn share(at: f32, start: usize, length: usize) -> u16 {
    // The middle of the pixel.
    let share = (at - start as f32 + 0.5) / length as f32;
    (share.clamp(0., 1.) * 65535.) as u16
}

impl Press {
    /// `holds`: the mouse belongs to the game. `desktop`: its shape is that of the
    /// picture in the window.
    pub fn words(
        &mut self,
        events: &[Event],
        holds: bool,
        window: (usize, usize),
        desktop: (usize, usize),
    ) -> Vec<Word> {
        let short = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let mut words = Vec::new();
        for event in events {
            let over = holds || self.inside;
            words.extend(match *event {
                Event::Key(code, down) => Some(Word::Key { code, down }),
                Event::Move(x, y) if !holds && desktop.0 > 0 && desktop.1 > 0 => {
                    let (left, top, width, height) = viewport(window, desktop);
                    let within = |at: f32, start: usize, length: usize| {
                        (start as f32..(start + length) as f32).contains(&at)
                    };
                    self.inside = within(x, left, width) && within(y, top, height);
                    Some(Word::Place {
                        x: share(x, left, width),
                        y: share(y, top, height),
                    })
                }
                Event::Slide(x, y) if holds => Some(Word::Slide {
                    x: short(x),
                    y: short(y),
                }),
                Event::Button(button, down) if over || !down => {
                    let which = match button {
                        MouseButton::Left => 0,
                        MouseButton::Right => 1,
                        MouseButton::Middle => 2,
                        MouseButton::X1 => 3,
                        MouseButton::X2 => 4,
                    };
                    Some(Word::Button { which, down })
                }
                Event::Wheel(upright, units) if over => Some(Word::Wheel {
                    upright,
                    units: short(units),
                }),
                _ => None,
            });
        }
        words
    }
}

#[test]
fn the_pointer_or_the_mouse_itself() {
    let mut press = Press::default();
    let left = |down| Event::Button(MouseButton::Left, down);
    // A picture of 1600x900 in a window with black above and below.
    let mut run = |holds, events: &[Event]| press.words(events, holds, (1600, 1100), (1920, 1080));
    let place = |x, y| Word::Place { x, y };
    let button = |down| Word::Button { which: 0, down };
    // Beside the picture nothing is pressed, but everything is let go of.
    let out = run(
        false,
        &[
            Event::Move(800., 50.),
            left(true),
            Event::Wheel(true, 120),
            left(false),
        ],
    );
    assert_eq!(out, [place(32787, 0), button(false)]);
    let out = run(
        false,
        &[Event::Move(0., 100.), Event::Slide(5, 5), left(true)],
    );
    assert_eq!(out, [place(20, 36), button(true)]);
    let out = run(
        false,
        &[
            Event::Move(1599., 999.),
            Event::Key(0xe048, true),
            Event::Wheel(false, -40),
        ],
    );
    let words = [
        place(65514, 65498),
        Word::Key {
            code: 0xe048,
            down: true,
        },
        Word::Wheel {
            upright: false,
            units: -40,
        },
    ];
    assert_eq!(out, words);
    // The game has the mouse: where the hidden pointer is does not matter.
    let out = run(false, &[Event::Move(800., 50.)]);
    assert_eq!(out.len(), 1);
    let out = run(
        true,
        &[Event::Move(800., 50.), Event::Slide(-7, 70_000), left(true)],
    );
    assert_eq!(out, [Word::Slide { x: -7, y: 32767 }, button(true)]);
}
