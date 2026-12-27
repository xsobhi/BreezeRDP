//! JNI for `io.github.xsobhi.breezerdp.Native`: thin calls into `phone_session.rs`.
//! A handle is a boxed value that Kotlin frees once.
use crate::{Cursor, Desktop, Event, Input, News, Options, Profile, Question, readable};
use crate::{Doubt, accept, known, probe};
use jni::{
    JNIEnv,
    objects::{JClass, JIntArray, JObject, JObjectArray, JString},
    sys::{JNIEnv as RawEnv, jboolean, jint, jlong, jobject},
};
use std::{ffi::c_void, fs::File, os::fd::FromRawFd, path::PathBuf, time::Duration};

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[link(name = "jnigraphics")]
unsafe extern "C" {
    fn AndroidBitmap_getInfo(env: *mut RawEnv, bitmap: jobject, info: *mut BitmapInfo) -> i32;
    fn AndroidBitmap_lockPixels(env: *mut RawEnv, bitmap: jobject, pixels: *mut *mut c_void)
    -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut RawEnv, bitmap: jobject) -> i32;
}

const RGBA_8888: i32 = 1;

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn java<'a>(env: &mut JNIEnv<'a>, s: &str) -> JString<'a> {
    env.new_string(s).unwrap_or_default()
}

/// SAFETY for every `handle`: it came from `open` and was not freed. Kotlin
/// calls all of this from the main thread, except `event`, whose thread ends
/// before `free`.
unsafe fn desktop<'a>(handle: jlong) -> &'a Desktop {
    unsafe { &*(handle as *const Desktop) }
}

macro_rules! export {
    ($name:ident ($env:ident $(, $arg:ident : $kind:ty)*) $(-> $out:ty)? $body:block) => {
        #[unsafe(no_mangle)]
        pub extern "system" fn $name<'a>(
            #[allow(unused_mut, unused_variables)] mut $env: JNIEnv<'a>,
            _: JClass<'a>
            $(, $arg: $kind)*
        ) $(-> $out)? $body
    };
}

// Null: nothing to ask. Otherwise the question's handle and texts.
export!(Java_io_github_xsobhi_breezerdp_Native_probe(env, host: JString<'a>, port: jint, trusted: JString<'a>) -> JObjectArray<'a> {
    let (host, trusted) = (text(&mut env, &host), PathBuf::from(text(&mut env, &trusted)));
    let question = match probe(&host, port as u16, &trusted) {
        Ok(Some(question)) => question,
        Ok(None) => return JObjectArray::default(),
        Err(e) => {
            let _ = env.throw_new("java/io/IOException", e.to_string());
            return JObjectArray::default();
        }
    };
    let seen = &question.seen.certificate;
    let old = match &question.doubt {
        Doubt::Changed(old) => readable(old),
        _ => String::new(),
    };
    let mut list = vec![
        String::new(),
        question.title().into(),
        if question.is_warning() { "1".into() } else { String::new() },
        question.address.clone(),
        seen.name.clone(),
        seen.issuer.clone(),
        format!("{} – {}", seen.from, seen.until),
        readable(&seen.pin),
        old,
    ];
    list.extend(question.explain().into_iter().map(String::from));
    list[0] = (Box::into_raw(Box::new(question)) as jlong).to_string();
    let Ok(array) = env.new_object_array(list.len() as i32, "java/lang/String", JObject::null()) else {
        return JObjectArray::default();
    };
    for (i, item) in list.iter().enumerate() {
        let item = java(&mut env, item);
        let _ = env.set_object_array_element(&array, i as i32, item);
    }
    array
});

// Takes the question back: saves the yes, or only frees it.
export!(Java_io_github_xsobhi_breezerdp_Native_answer(env, question: jlong, yes: jboolean, trusted: JString<'a>) {
    // SAFETY: from `probe`, answered once.
    let question = unsafe { Box::from_raw(question as *mut Question) };
    let trusted = PathBuf::from(text(&mut env, &trusted));
    if yes != 0 && let Err(e) = accept(&question, &trusted) {
        let _ = env.throw_new("java/io/IOException", e.to_string());
    }
});

export!(Java_io_github_xsobhi_breezerdp_Native_open(env, host: JString<'a>, port: jint, user: JString<'a>, domain: JString<'a>, password: JString<'a>, profile: jint, trusted: JString<'a>) -> jlong {
    let domain = Some(text(&mut env, &domain)).filter(|d| !d.is_empty());
    let trusted = PathBuf::from(text(&mut env, &trusted));
    record_panics(trusted.with_file_name("crash.txt"));
    let options = Options {
        host: text(&mut env, &host),
        port: port as u16,
        user: text(&mut env, &user),
        domain,
        pin: None,
        profile: match profile {
            0 => Profile::Slow,
            2 => Profile::Native,
            _ => Profile::Balanced,
        },
        password: text(&mut env, &password),
        udp: true,
        clipboard: true,
        // Sound costs about 180 kbit/s: not on a slow line.
        sound: profile != 0,
        // The session keeps them beside the list of trusted computers.
        pictures: false,
        pictures_in: None,
        saver: false,
        size: None,
    };
    Box::into_raw(Box::new(Desktop::open(options, trusted))) as jlong
});

export!(Java_io_github_xsobhi_breezerdp_Native_event(env, handle: jlong, wait: jint) -> JString<'a> {
    let event = unsafe { desktop(handle) }.event(Duration::from_millis(wait.max(0) as u64));
    let words = match event {
        None => return JString::default(),
        Some(Event::Size(w, h)) => format!("size {w} {h}"),
        Some(Event::Changed) => "changed".into(),
        Some(Event::Reconnecting(n)) => format!("reconnecting {n}"),
        Some(Event::Cursor) => "cursor".into(),
        Some(Event::Clipboard) => "clipboard".into(),
        Some(Event::Files(News::Files)) => "files".into(),
        Some(Event::Files(News::Percent(n))) => format!("saving {n}"),
        Some(Event::Files(News::Saved(whole))) => format!("saved {}", u8::from(whole)),
        Some(Event::Closed(why)) => format!("closed {why}"),
        Some(Event::Untrusted) => "untrusted".into(),
    };
    java(&mut env, &words)
});

fn ints<'a>(env: &mut JNIEnv<'a>, values: Option<impl AsRef<[i32]>>) -> JIntArray<'a> {
    let Some(values) = values else {
        return JIntArray::default();
    };
    let values = values.as_ref();
    let Ok(array) = env.new_int_array(values.len() as i32) else {
        return JIntArray::default();
    };
    let _ = env.set_int_array_region(&array, 0, values);
    array
}

export!(Java_io_github_xsobhi_breezerdp_Native_dirty(env, handle: jlong) -> JIntArray<'a> {
    let taken = unsafe { desktop(handle) }.frame(|frame| frame.dirty.take());
    ints(&mut env, taken.map(|r| r.map(|v| v as i32)))
});

export!(Java_io_github_xsobhi_breezerdp_Native_copy(env, handle: jlong, tile: JObject<'a>, x: jint, y: jint, l: jint, t: jint, r: jint, b: jint) -> jboolean {
    let raw = env.get_raw();
    let target = tile.as_raw();
    let mut info = BitmapInfo::default();
    // SAFETY: `tile` is a live Bitmap for the length of this call.
    if unsafe { AndroidBitmap_getInfo(raw, target, &mut info) } != 0 || info.format != RGBA_8888 {
        return 0;
    }
    let size = (info.width as usize, info.height as usize, info.stride as usize);
    let mut pixels = std::ptr::null_mut();
    // SAFETY: as above.
    if unsafe { AndroidBitmap_lockPixels(raw, target, &mut pixels) } != 0 {
        return 0;
    }
    // SAFETY: a locked bitmap has `height` rows of `stride` bytes, and only this
    // thread touches it until it is unlocked.
    let bytes = unsafe { std::slice::from_raw_parts_mut(pixels.cast::<u8>(), size.1 * size.2) };
    let copied = unsafe { desktop(handle) }
        .frame(|frame| frame.copy(bytes, size, (x, y), [l, t, r, b]));
    unsafe { AndroidBitmap_unlockPixels(raw, target) };
    u8::from(copied)
});

export!(Java_io_github_xsobhi_breezerdp_Native_known(env, host: JString<'a>, port: jint, trusted: JString<'a>) -> jboolean {
    let host = text(&mut env, &host);
    let trusted = PathBuf::from(text(&mut env, &trusted));
    u8::from(known(&host, port as u16, &trusted))
});

// Null: this side's own arrow. Empty: hidden. Else width, height, the hot spot
// and the pixels as ARGB, not premultiplied.
export!(Java_io_github_xsobhi_breezerdp_Native_cursor(env, handle: jlong) -> JIntArray<'a> {
    let look = match unsafe { desktop(handle) }.cursor() {
        Cursor::Arrow => None,
        Cursor::Hidden => Some(Vec::new()),
        Cursor::Shape(s) => {
            let head = [s.width, s.height, s.hotspot_x, s.hotspot_y].map(i32::from);
            let pixels = s.bitmap_data.as_chunks().0.iter();
            let argb = pixels.map(|&[r, g, b, a]| i32::from_be_bytes([a, r, g, b]));
            Some(head.into_iter().chain(argb).collect())
        }
    };
    ints(&mut env, look)
});

export!(Java_io_github_xsobhi_breezerdp_Native_line(env, handle: jlong) -> JIntArray<'a> {
    let line = unsafe { desktop(handle) }.line().map(|line| {
        [
            line.round_trip.map_or(-1, |ms| ms as i32),
            line.received_kbits as i32,
            i32::from(line.udp),
            i32::from(line.video),
        ]
    });
    ints(&mut env, line)
});

// kind: 0 pointer to (a, b), 1 button a down b, 2 wheel vertical a units b,
// 3 key a down b, 4 release all.
export!(Java_io_github_xsobhi_breezerdp_Native_input(env, handle: jlong, kind: jint, a: jint, b: jint) {
    let input = match kind {
        0 => Input::Move(a.clamp(0, 0xffff) as u16, b.clamp(0, 0xffff) as u16),
        1 => Input::Button(a as u8, b != 0),
        2 => Input::Wheel(a != 0, b as i16),
        3 => Input::Key(a as u16, b != 0),
        _ => Input::ReleaseAll,
    };
    unsafe { desktop(handle) }.input(input);
});

export!(Java_io_github_xsobhi_breezerdp_Native_type(env, handle: jlong, typed: JString<'a>, keys: jboolean) {
    let typed = text(&mut env, &typed);
    unsafe { desktop(handle) }.input(Input::Text(typed, keys != 0));
});

export!(Java_io_github_xsobhi_breezerdp_Native_resize(env, handle: jlong, width: jint, height: jint, scale: jint) {
    unsafe { desktop(handle) }.resize(width as u32, height as u32, scale as u32);
});

export!(Java_io_github_xsobhi_breezerdp_Native_visible(env, handle: jlong, yes: jboolean) {
    unsafe { desktop(handle) }.visible(yes != 0);
});

export!(Java_io_github_xsobhi_breezerdp_Native_reconnect(env, handle: jlong) {
    unsafe { desktop(handle) }.reconnect();
});

export!(Java_io_github_xsobhi_breezerdp_Native_close(env, handle: jlong) {
    unsafe { desktop(handle) }.close();
});

export!(Java_io_github_xsobhi_breezerdp_Native_free(env, handle: jlong) {
    // SAFETY: from `open`, freed once.
    drop(unsafe { Box::from_raw(handle as *mut Desktop) });
});

export!(Java_io_github_xsobhi_breezerdp_Native_setClipboard(env, handle: jlong, copied: JString<'a>) {
    let copied = text(&mut env, &copied);
    unsafe { desktop(handle) }.set_clipboard(copied);
});

export!(Java_io_github_xsobhi_breezerdp_Native_takeClipboard(env, handle: jlong) -> JString<'a> {
    let copied = unsafe { desktop(handle) }.take_clipboard().unwrap_or_default();
    java(&mut env, &copied)
});

// The descriptors are the core's from here on: it closes them.
export!(Java_io_github_xsobhi_breezerdp_Native_sendFiles(env, handle: jlong, names: JObjectArray<'a>, fds: JIntArray<'a>) -> jboolean {
    let count = env.get_array_length(&fds).unwrap_or(0).max(0);
    let mut numbers = vec![0; count as usize];
    if env.get_int_array_region(&fds, 0, &mut numbers).is_err() {
        return 0;
    }
    let mut files = Vec::new();
    for (i, fd) in (0..).zip(numbers) {
        // SAFETY: Kotlin detached each descriptor for this call, once.
        let file = unsafe { File::from_raw_fd(fd) };
        let name = env.get_object_array_element(&names, i).map(JString::from);
        let name = name.map(|n| text(&mut env, &n)).unwrap_or_default();
        files.push((name, file));
    }
    u8::from(unsafe { desktop(handle) }.send_files(files))
});

// Name and size (empty if unknown) in turn.
export!(Java_io_github_xsobhi_breezerdp_Native_remoteFiles(env, handle: jlong) -> JObjectArray<'a> {
    let files = unsafe { desktop(handle) }.remote_files();
    let Ok(array) = env.new_object_array((files.len() * 2) as i32, "java/lang/String", JObject::null()) else {
        return JObjectArray::default();
    };
    for (i, (name, size)) in (0..).zip(files) {
        let name = java(&mut env, &name);
        let size = java(&mut env, &size.map_or(String::new(), |s| s.to_string()));
        let _ = env.set_object_array_element(&array, i * 2, name);
        let _ = env.set_object_array_element(&array, i * 2 + 1, size);
    }
    array
});

export!(Java_io_github_xsobhi_breezerdp_Native_saveFile(env, handle: jlong, index: jint, fd: jint) -> jboolean {
    // SAFETY: Kotlin detached the descriptor for this call.
    let out = unsafe { File::from_raw_fd(fd) };
    u8::from(unsafe { desktop(handle) }.save_file(index.max(0) as usize, out))
});

export!(Java_io_github_xsobhi_breezerdp_Native_stopSaving(env, handle: jlong) {
    unsafe { desktop(handle) }.stop_saving();
});

/// Where the core failed, for the person to photograph. The message is left
/// out: it could hold an address or a name.
fn record_panics(file: PathBuf) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(move |panic| {
            let at = panic
                .location()
                .map(ToString::to_string)
                .unwrap_or_default();
            let _ = std::fs::write(&file, format!("Core failed at {at}\n"));
        }));
    });
}
