//! A server drops input while it changes the size of the desktop. A key whose
//! release is lost like that would stay down there and repeat for ever.
use ironrdp_pdu::input::{
    fast_path::{FastPathInputEvent as Input, KeyboardFlags},
    mouse::PointerFlags,
    mouse_x::PointerXFlags,
};

/// Keys and buttons that came up since the last request for a new size.
#[derive(Default)]
pub struct Late(Vec<Input>);

impl Late {
    pub fn note(&mut self, events: &[Input]) {
        for event in events {
            if let Some(up) = release(event) {
                self.0.retain(|old| !same(old, &up));
                if *event == up {
                    self.0.push(up);
                }
            }
        }
    }

    pub fn take(&mut self) -> Vec<Input> {
        std::mem::take(&mut self.0)
    }
}

// The event that ends this press, or the release itself.
fn release(event: &Input) -> Option<Input> {
    let mut up = *event;
    match &mut up {
        Input::KeyboardEvent(flags, _) => flags.insert(KeyboardFlags::RELEASE),
        Input::MouseEvent(mouse) => {
            let buttons = PointerFlags::LEFT_BUTTON
                | PointerFlags::RIGHT_BUTTON
                | PointerFlags::MIDDLE_BUTTON_OR_WHEEL;
            if !mouse.flags.intersects(buttons) {
                return None;
            }
            mouse.flags.remove(PointerFlags::DOWN);
        }
        Input::MouseEventEx(mouse) => mouse.flags.remove(PointerXFlags::DOWN),
        _ => return None,
    }
    Some(up)
}

fn same(a: &Input, b: &Input) -> bool {
    match (a, b) {
        (Input::MouseEvent(a), Input::MouseEvent(b)) => a.flags == b.flags,
        (Input::MouseEventEx(a), Input::MouseEventEx(b)) => a.flags == b.flags,
        _ => a == b,
    }
}

#[test]
fn only_what_is_up_now_is_released_again() {
    use ironrdp_input::{Database, MouseButton, MousePosition, Operation::*, Scancode};
    let (mut keys, mut late) = (Database::new(), Late::default());
    let key = |code| Scancode::from_u16(code);
    late.note(&keys.apply([
        KeyPressed(key(0x1e)),
        KeyReleased(key(0x1e)),
        KeyPressed(key(0xe01d)),
        KeyReleased(key(0xe01d)),
        KeyPressed(key(0x1d)), // held
        MouseMove(MousePosition { x: 5, y: 6 }),
        MouseButtonPressed(MouseButton::Left),
        MouseButtonReleased(MouseButton::Left),
        MouseButtonPressed(MouseButton::X1),
        MouseButtonReleased(MouseButton::X1),
        MouseMove(MousePosition { x: 7, y: 8 }),
    ]));
    // Down again, so it must stay down.
    late.note(&keys.apply([KeyPressed(key(0x1e)), MouseButtonPressed(MouseButton::Left)]));
    let left = late.take();
    assert_eq!(left.len(), 2);
    let control = KeyboardFlags::RELEASE | KeyboardFlags::EXTENDED;
    assert_eq!(left[0], Input::KeyboardEvent(control, 0x1d));
    assert!(matches!(left[1], Input::MouseEventEx(m) if m.flags == PointerXFlags::BUTTON1));
    late.note(&keys.release_all());
    assert_eq!(late.take().len(), 3);
}
