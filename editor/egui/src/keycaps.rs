//! What the keyboard in use prints on the keys the keymap reads by their place (`keys::Chord`): the
//! signs' keys, and a letter's where the layout puts a sign there. Asked of the system as passes
//! begin, at most once a second, so a layout switched while the editor runs reaches everything that
//! names a key: XKB on X11, the keyboard layout of the window's thread on Windows, the input source's
//! layout on macOS. Wayland tells a window its keymap only through the window's own connection, which
//! winit keeps, so there the keys keep the names a US keyboard prints.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::Key as K;

/// The places, by egui's name for the key a US keyboard has there: its PC scancode (set 1, which is
/// also its Linux evdev code) and its macOS virtual key code (Events.h's kVK_ANSI_*), the codes winit
/// reads a key's place from.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows", target_os = "macos")), allow(dead_code))]
const PLACES: [(K, u16, u16); 37] = [
    (K::Backtick, 0x29, 0x32), (K::Minus, 0x0c, 0x1b), (K::Equals, 0x0d, 0x18),
    (K::Q, 0x10, 0x0c), (K::W, 0x11, 0x0d), (K::E, 0x12, 0x0e), (K::R, 0x13, 0x0f), (K::T, 0x14, 0x11),
    (K::Y, 0x15, 0x10), (K::U, 0x16, 0x20), (K::I, 0x17, 0x22), (K::O, 0x18, 0x1f), (K::P, 0x19, 0x23),
    (K::OpenBracket, 0x1a, 0x21), (K::CloseBracket, 0x1b, 0x1e),
    (K::A, 0x1e, 0x00), (K::S, 0x1f, 0x01), (K::D, 0x20, 0x02), (K::F, 0x21, 0x03), (K::G, 0x22, 0x05),
    (K::H, 0x23, 0x04), (K::J, 0x24, 0x26), (K::K, 0x25, 0x28), (K::L, 0x26, 0x25),
    (K::Semicolon, 0x27, 0x29), (K::Quote, 0x28, 0x27), (K::Backslash, 0x2b, 0x2a),
    (K::Z, 0x2c, 0x06), (K::X, 0x2d, 0x07), (K::C, 0x2e, 0x08), (K::V, 0x2f, 0x09), (K::B, 0x30, 0x0b),
    (K::N, 0x31, 0x2d), (K::M, 0x32, 0x2e),
    (K::Comma, 0x33, 0x2b), (K::Period, 0x34, 0x2f), (K::Slash, 0x35, 0x2c),
];

struct Caps {
    prints: Vec<(K, char)>,
    read: Option<Instant>,
}

static CAPS: Mutex<Caps> = Mutex::new(Caps { prints: Vec::new(), read: None });

// Whether `refresh` asks the system: a build for tests keeps a keyboard of its own until told to.
static ASKS: AtomicBool = AtomicBool::new(true);

/// What the keyboard in use prints on the key at `place`, as its cap shows it, or None where the
/// system has not said.
pub fn print(place: K) -> Option<char> {
    CAPS.lock().unwrap().prints.iter().find(|p| p.0 == place).map(|p| p.1)
}

/// Asks the system again, once a second at most: called as a pass begins.
pub fn refresh() {
    if !ASKS.load(Relaxed) || CAPS.lock().unwrap().read.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    let prints = read();
    *CAPS.lock().unwrap() = Caps { prints, read: Some(Instant::now()) };
}

// A character as a key's cap shows it: a letter in capitals, as caps print them, and a character that
// has no capital of one character (the German sharp s) as it is.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows", target_os = "macos")), allow(dead_code))]
fn cap(c: char) -> Option<char> {
    if c.is_control() || c.is_whitespace() {
        return None;
    }
    let mut up = c.to_uppercase();
    Some(match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    })
}

#[cfg(target_os = "linux")]
fn read() -> Vec<(K, char)> {
    x11::read().unwrap_or_default()
}

#[cfg(target_os = "windows")]
fn read() -> Vec<(K, char)> {
    windows::read()
}

#[cfg(target_os = "macos")]
fn read() -> Vec<(K, char)> {
    mac::read().unwrap_or_default()
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn read() -> Vec<(K, char)> {
    Vec::new()
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::sync::Mutex;

    use x11rb::protocol::xkb::{self, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;

    use super::{cap, K, PLACES};

    // SIDbase's own connection, made at the first read and kept; none under Wayland, which winit
    // takes over X11 where both are there (main.rs, x11pace).
    static CONN: Mutex<Option<Option<RustConnection>>> = Mutex::new(None);

    // The X keycodes asked for: an evdev code + 8, from the Minus place's (12) to the Slash place's (53).
    const FIRST: u8 = 20;
    const COUNT: u8 = 42;

    /// What each place prints in the XKB group in use: the first level of the key's symbols there.
    pub fn read() -> Option<Vec<(K, char)>> {
        let mut conn = CONN.lock().unwrap();
        let conn = conn.get_or_insert_with(connect).as_ref()?;
        let core = xkb::ID::USE_CORE_KBD.into();
        let state = conn.xkb_get_state(core).ok()?;
        let map = conn.xkb_get_map(core, 0u16.into(), xkb::MapPart::KEY_SYMS, 0, 0, FIRST, COUNT, 0, 0, 0, 0, 0u16.into(), 0, 0, 0, 0, 0, 0).ok()?;
        let group = u8::from(state.reply().ok()?.group) as usize;
        let syms = map.reply().ok()?.map.syms_rtrn?;
        Some(PLACES.iter().filter_map(|&(k, code, _)| {
            let s = syms.get((code + 8 - FIRST as u16) as usize)?;
            let (groups, width) = ((s.group_info & 0x0f) as usize, s.width as usize);
            if groups == 0 {
                return None;
            }
            // a key with fewer groups than the one in use wraps, as XKB's default has it
            let sym = *s.syms.get(group % groups * width)?;
            Some((k, cap(char_of(sym)?)?))
        }).collect())
    }

    fn connect() -> Option<RustConnection> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return None;
        }
        let (conn, _) = x11rb::connect(None).ok()?;
        let supported = conn.xkb_use_extension(1, 0).ok()?.reply().ok()?.supported;
        supported.then_some(conn)
    }

    // A keysym's character, and a dead key's by the accent it puts on the next letter, which is what
    // its cap shows.
    fn char_of(sym: u32) -> Option<char> {
        const DEAD: [(u32, char); 13] = [
            (0xfe50, '`'), (0xfe51, '\u{b4}'), (0xfe52, '^'), (0xfe53, '~'), (0xfe54, '\u{af}'), (0xfe55, '\u{2d8}'),
            (0xfe56, '\u{2d9}'), (0xfe57, '\u{a8}'), (0xfe58, '\u{2da}'), (0xfe59, '\u{2dd}'), (0xfe5a, '\u{2c7}'),
            (0xfe5b, '\u{b8}'), (0xfe5c, '\u{2db}'),
        ];
        DEAD.iter().find(|d| d.0 == sym).map(|d| d.1).or_else(|| xkeysym::Keysym::from(sym).key_char())
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::{cap, K, PLACES};

    #[link(name = "user32")]
    extern "system" {
        fn GetKeyboardLayout(thread: u32) -> isize;
        fn MapVirtualKeyExW(code: u32, map_type: u32, layout: isize) -> u32;
    }
    const VSC_TO_VK: u32 = 1;
    const VK_TO_CHAR: u32 = 2;

    /// What each place prints in the layout of the thread asking, which is the window's: a switch of
    /// layout made in the window changes that thread's. A dead key's accent comes in the low word too,
    /// its flag in the top bit.
    pub fn read() -> Vec<(K, char)> {
        // SAFETY: plain Win32 calls on values; a layout handle of 0 is the thread's own.
        let hkl = unsafe { GetKeyboardLayout(0) };
        PLACES.iter().filter_map(|&(k, sc, _)| {
            let vk = unsafe { MapVirtualKeyExW(sc as u32, VSC_TO_VK, hkl) };
            if vk == 0 {
                return None;
            }
            let c = unsafe { MapVirtualKeyExW(vk, VK_TO_CHAR, hkl) } & 0xffff;
            Some((k, cap(char::from_u32(c)?)?))
        }).collect()
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    use super::{cap, K, PLACES};

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
        fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
        fn LMGetKbdType() -> u8;
        #[allow(clippy::too_many_arguments)]
        fn UCKeyTranslate(layout: *const c_void, code: u16, action: u16, modifiers: u32, kbd_type: u32, options: u32,
                          dead: *mut u32, max_len: usize, len: *mut usize, chars: *mut u16) -> i32;
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(cf: *const c_void);
    }
    // kUCKeyActionDisplay; kUCKeyTranslateNoDeadKeysMask, for a dead key's accent itself
    const DISPLAY: u16 = 3;
    const NO_DEAD_KEYS: u32 = 1;

    /// What each place prints in the keyboard layout in use. The input source calls must come from the
    /// main thread, which is where the editor's passes run.
    pub fn read() -> Option<Vec<(K, char)>> {
        // SAFETY: the source is released once read; the layout data it holds is read only while it lives.
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return None;
            }
            let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
            let prints = (!data.is_null()).then(|| {
                let layout = CFDataGetBytePtr(data) as *const c_void;
                let kbd = LMGetKbdType() as u32;
                PLACES.iter().filter_map(|&(k, _, code)| {
                    let (mut dead, mut len, mut buf) = (0u32, 0usize, [0u16; 4]);
                    let status = UCKeyTranslate(layout, code, DISPLAY, 0, kbd, NO_DEAD_KEYS, &mut dead, buf.len(), &mut len, buf.as_mut_ptr());
                    if status != 0 || len == 0 {
                        return None;
                    }
                    let c = char::decode_utf16(buf[..len.min(buf.len())].iter().copied()).next()?.ok()?;
                    Some((k, cap(c)?))
                }).collect()
            });
            CFRelease(source);
            prints
        }
    }
}
