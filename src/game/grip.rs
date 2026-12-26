//! Whether the mouse belongs to the game: hidden, held in the window, and
//! reported by how far it moves. Follows the pointer of the other computer, which
//! games hide when they want the mouse, until the person says otherwise.

#[derive(Default)]
pub struct Grip {
    /// Of the other computer's pointer. None: not known.
    hidden: Option<bool>,
    /// Chosen with the key.
    choice: Option<bool>,
}

impl Grip {
    pub fn holds(&self) -> bool {
        self.choice.unwrap_or(self.hidden == Some(true))
    }

    pub fn pointer(&mut self, hidden: bool) {
        self.hidden = Some(hidden);
        // Of one mind again: from here on a menu gives the mouse back by itself.
        if self.choice == self.hidden {
            self.choice = None;
        }
    }

    /// Always changes something: whoever wants the mouse back gets it.
    pub fn key(&mut self) {
        let other = !self.holds();
        self.choice = (self.hidden != Some(other)).then_some(other);
    }
}

#[test]
fn the_key_always_gets_the_mouse_back() {
    let mut grip = Grip::default();
    assert!(!grip.holds());
    // A host that knows nothing of its pointer: only the key counts.
    grip.key();
    assert!(grip.holds());
    grip.key();
    assert!(!grip.holds());
    grip.pointer(true);
    // The person has just asked for the mouse.
    assert!(!grip.holds());
    grip.key();
    assert!(grip.holds());
    // A menu, and back into the game.
    grip.pointer(false);
    assert!(!grip.holds());
    grip.pointer(true);
    assert!(grip.holds());
    grip.key();
    assert!(!grip.holds());
    // Whatever the game does, twice the key is where it was.
    for hidden in [true, false, true] {
        grip.pointer(hidden);
        let before = grip.holds();
        grip.key();
        assert_ne!(grip.holds(), before);
        grip.key();
        assert_eq!(grip.holds(), before);
    }
}
