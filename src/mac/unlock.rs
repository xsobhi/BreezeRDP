//! The lock screen in front of the desktop. Whoever signs in has given the
//! password it asks for, so it is typed there, and never anywhere else.
use objc2::{msg_send, rc::Retained, runtime::AnyObject};
use std::{
    ffi::c_void,
    ptr::null,
    thread::sleep,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const RETURN: u16 = 36;
const SPACE: u16 = 49;
const LEFT: u16 = 123;
/// One event carries no more.
const MOST: usize = 20;
const PATIENCE: Duration = Duration::from_secs(4);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *mut AnyObject;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *const c_void;
    fn CGEventKeyboardSetUnicodeString(event: *const c_void, len: usize, text: *const u16);
    fn CGEventSetFlags(event: *const c_void, flags: u64);
    fn CGEventPost(to: u32, event: *const c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(it: *const c_void);
}

/// This user's lock screen is what the display shows.
fn locked() -> bool {
    // SAFETY: a dictionary of our own, or nothing. Its keys are texts and what
    // is asked for are numbers, or missing.
    unsafe {
        let Some(session) = Retained::from_raw(CGSessionCopyCurrentDictionary()) else {
            return false;
        };
        let strings = objc2::class!(NSString);
        let yes = |key: &std::ffi::CStr| {
            let key: Retained<AnyObject> = msg_send![strings, stringWithUTF8String: key.as_ptr()];
            let value: Option<Retained<AnyObject>> = msg_send![&*session, objectForKey: &*key];
            value.is_some_and(|value| msg_send![&*value, boolValue])
        };
        yes(c"kCGSSessionOnConsoleKey") && yes(c"CGSSessionScreenIsLocked")
    }
}

fn press(key: u16, text: &[u16]) {
    for down in [true, false] {
        // SAFETY: the event is ours, and the text is copied into it.
        unsafe {
            let event = CGEventCreateKeyboardEvent(null(), key, down);
            if event.is_null() {
                return;
            }
            CGEventSetFlags(event, 0);
            if !text.is_empty() {
                CGEventKeyboardSetUnicodeString(event, text.len(), text.as_ptr());
            }
            CGEventPost(0, event);
            CFRelease(event);
        }
    }
}

/// As many characters as fit, and none cut in half.
fn pieces(password: &str) -> Vec<Zeroizing<Vec<u16>>> {
    let mut all = vec![Zeroizing::new(Vec::with_capacity(MOST))];
    for c in password.chars() {
        if all[all.len() - 1].len() + c.len_utf16() > MOST {
            all.push(Zeroizing::new(Vec::with_capacity(MOST)));
        }
        let last = all.len() - 1;
        all[last].extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    all
}

/// Blocks for some seconds if the screen is locked. The password is right:
/// a wrong one would count against the user.
pub fn unlock(password: &str) {
    // SAFETY: a question.
    if !locked() || !unsafe { CGPreflightPostEventAccess() } {
        return;
    }
    // It shows the time first, and the field for the password after a key.
    press(LEFT, &[]);
    sleep(Duration::from_millis(700));
    for piece in pieces(password) {
        // Somebody may have been faster. What is typed then would go to an app.
        if !locked() {
            return;
        }
        press(SPACE, &piece);
        sleep(Duration::from_millis(50));
    }
    if !locked() {
        return;
    }
    press(RETURN, &[]);
    let end = Instant::now() + PATIENCE;
    while locked() {
        if Instant::now() > end {
            eprintln!("The lock screen did not take the password");
            return;
        }
        sleep(Duration::from_millis(100));
    }
    eprintln!("Unlocked");
}

#[test]
fn long_passwords_go_in_pieces() {
    let long = format!("{}😀b", "a".repeat(19));
    let parts = pieces(&long);
    assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [19, 3]);
    let joined: Vec<u16> = parts.iter().flat_map(|p| p.iter().copied()).collect();
    assert_eq!(String::from_utf16(&joined).unwrap(), long);
    assert_eq!(pieces("abc").len(), 1);
}
