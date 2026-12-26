//! What Windows' taskbar and settings know about this program: one identity
//! for all its windows, its icon, and the colours the person has chosen.

#[link(name = "shell32")]
unsafe extern "system" {
    fn SetCurrentProcessExplicitAppUserModelID(id: *const u16) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn LoadImageW(module: isize, name: usize, kind: u32, w: i32, h: i32, how: u32) -> isize;
    fn SendMessageW(window: isize, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn EnumWindows(each: unsafe extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
    fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    fn IsWindowVisible(window: isize) -> i32;
    fn PostMessageW(window: isize, message: u32, wparam: usize, lparam: isize) -> i32;
    fn EnumThreadWindows(
        thread: u32,
        each: unsafe extern "system" fn(isize, isize) -> i32,
        data: isize,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GetCurrentThreadId() -> u32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        path: *const u16,
        name: *const u16,
        how: u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
}

/// Also in packaging/windows.wxs, for the shortcut.
const ID: &str = "xsobhi.BreezeRDP";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Before the first window: the start window, the sessions and the pinned
/// shortcut are one button in the taskbar.
pub fn identify() {
    // SAFETY: a string with its end, copied during the call. Failure changes nothing.
    unsafe { SetCurrentProcessExplicitAppUserModelID(wide(ID).as_ptr()) };
}

/// Give a window the program's icon, for title bar, taskbar and Alt+Tab.
pub fn icon(window: isize) {
    // SAFETY: plain values. The icons are shared and never freed: IMAGE_ICON,
    // LR_SHARED, WM_SETICON. 49 and 11 are the sizes of small and big icons.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        for (which, metric) in [(0, 49), (1, 11)] {
            let size = GetSystemMetrics(metric);
            let icon = LoadImageW(module, 1, 1, size, size, 0x8000);
            if icon != 0 {
                SendMessageW(window, 0x80, which, icon);
            }
        }
    }
}

/// The same for the windows of this thread, whose library does not tell the handle.
pub fn icon_here() {
    unsafe extern "system" fn each(window: isize, _: isize) -> i32 {
        icon(window);
        1
    }
    // SAFETY: the function above lives as long as the program.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), each, 0) };
}

/// Ask the windows of a program to close, like the button in the title bar.
/// False: it has none.
pub fn close(process: u32) -> bool {
    unsafe extern "system" fn each(window: isize, data: isize) -> i32 {
        let mut owner = 0;
        // SAFETY: `data` is the pair below, which nothing else uses during
        // this call. 0x10 is WM_CLOSE.
        unsafe {
            let (process, found) = &mut *(data as *mut (u32, bool));
            GetWindowThreadProcessId(window, &raw mut owner);
            if owner == *process && IsWindowVisible(window) != 0 {
                *found |= PostMessageW(window, 0x10, 0, 0) != 0;
            }
        }
        1
    }
    let mut data = (process, false);
    // SAFETY: the calls come before this one returns.
    unsafe { EnumWindows(each, &raw mut data as isize) };
    data.1
}

/// The accent colour in the shades Windows 11 uses for buttons on a light and
/// on a dark background.
pub fn accent() -> Option<[[u8; 3]; 2]> {
    let mut shades = [0u8; 32];
    let mut size = shades.len() as u32;
    let path = wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");
    // SAFETY: strings with their ends, and a buffer of the size given. The key
    // is HKEY_CURRENT_USER, 8 allows binary values only.
    let error = unsafe {
        RegGetValueW(
            0x8000_0001u32 as i32 as isize,
            path.as_ptr(),
            wide("AccentPalette").as_ptr(),
            8,
            std::ptr::null_mut(),
            shades.as_mut_ptr(),
            &raw mut size,
        )
    };
    // Eight colours from light to dark, four bytes each. The fourth is the plain one.
    let shade = |n: usize| [shades[n * 4], shades[n * 4 + 1], shades[n * 4 + 2]];
    (error == 0 && size == 32).then(|| [shade(4), shade(1)])
}
