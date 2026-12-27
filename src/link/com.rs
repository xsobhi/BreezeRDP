//! Windows ends COM for the whole program when the last thread that started it
//! gives it back.
use std::sync::Once;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoIncrementMTAUsage(cookie: *mut isize) -> i32;
}

/// iroh asks WMI for the network on threads of its own, relying on whichever
/// thread has COM. That may be the H.264 decoder, which gives it back when a
/// session ends, in the middle of iroh's call. So it stays until the program ends.
pub fn keep() {
    static KEPT: Once = Once::new();
    // SAFETY: the cookie is a place for one handle. Nobody gives it back.
    KEPT.call_once(|| _ = unsafe { CoIncrementMTAUsage(&mut 0) });
}
