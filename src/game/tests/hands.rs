//! What the host does with the viewer's words, and that nothing stays pressed.
use crate::game::{
    hands::{Device, Hands},
    word::{Pad, Word},
};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<String>>>);
impl Paper {
    fn note(&self, text: String) {
        self.0.lock().unwrap().push(text);
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}
impl Device for Paper {
    fn key(&mut self, code: u16, down: bool) {
        self.note(format!("key {code:x} {down}"));
    }
    fn button(&mut self, which: u8, down: bool) {
        self.note(format!("button {which} {down}"));
    }
    fn wheel(&mut self, upright: bool, units: i16) {
        self.note(format!("wheel {upright} {units}"));
    }
    fn slide(&mut self, x: i16, y: i16) {
        self.note(format!("slide {x} {y}"));
    }
    fn place(&mut self, x: u16, y: u16) {
        self.note(format!("place {x} {y}"));
    }
    fn pad(&mut self, which: u8, state: Option<Pad>) {
        self.note(format!("pad {which} {:?}", state.map(|p| p.buttons)));
    }
}

fn key(code: u16, down: bool) -> Word {
    Word::Key { code, down }
}

#[test]
fn everything_held_is_let_go_of() {
    let paper = Paper::default();
    let mut hands = Hands::new(paper.clone());
    let pad = |which, buttons| Word::Pad {
        which,
        state: Some(Pad {
            buttons,
            ..Pad::default()
        }),
    };
    let held = [
        key(0x11, true),
        key(0x11, true),
        key(0xe01d, true),
        key(0x1e, true),
        key(0x1e, false),
        Word::Button {
            which: 1,
            down: true,
        },
        pad(2, 0x1000),
    ];
    held.into_iter().for_each(|word| hands.does(word));
    let done = [
        "key 11 true",
        "key 11 true",
        "key e01d true",
        "key 1e true",
        "key 1e false",
        "button 1 true",
        "pad 2 Some(4096)",
    ];
    assert_eq!(paper.take(), done);
    hands.does(Word::LetGo);
    let free = [
        "key 11 false",
        "key e01d false",
        "button 1 false",
        "pad 2 Some(0)",
    ];
    assert_eq!(paper.take(), free);
    // What comes up afterwards has been let go of already.
    hands.does(key(0x11, false));
    hands.does(Word::Button {
        which: 1,
        down: false,
    });
    assert!(paper.take().is_empty());
    hands.does(key(0x39, true));
    paper.take();
    drop(hands);
    assert_eq!(
        paper.take(),
        ["key 39 false", "pad 2 Some(0)", "pad 2 None"]
    );
}

#[test]
fn nonsense_is_not_passed_to_the_system() {
    let paper = Paper::default();
    let mut hands = Hands::new(paper.clone());
    for word in [
        key(0, true),
        key(0x80, true),
        key(0xe100, true),
        key(0x1234, true),
        Word::Button {
            which: 5,
            down: true,
        },
        Word::Pad {
            which: 4,
            state: Some(Pad::default()),
        },
        Word::Pad {
            which: 1,
            state: None,
        },
        Word::Pointer { hidden: true },
    ] {
        hands.does(word);
    }
    assert!(paper.take().is_empty());
}
