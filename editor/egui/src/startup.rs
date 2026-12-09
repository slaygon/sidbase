// A start on Linux that does not open its window, or that opens it drawing on the processor alone.
// The window loads its libraries and OpenGL as it opens, not as the program starts, so a system that
// lacks one fails there, with an error that names nothing to install: this works out what is missing
// and tells the terminal. OpenGL that does not start on the graphics card is the one failure SIDbase
// gets past by itself, starting again on Mesa's software renderer. Started from a desktop's menu there
// is no terminal, so a window that never opens leaves its reasons nowhere to read; one that opens in
// software also tells the status bar (`Editor::drawing_in_software`).

use std::ffi::CString;
use std::os::unix::process::CommandExt as _;
use std::sync::atomic::{AtomicBool, Ordering};

// Set once the window's OpenGL is up: a failure or a panic before it is the start's.
static UP: AtomicBool = AtomicBool::new(false);

// Why the graphics card's OpenGL did not start, handed to the start made again in software for its
// status bar.
const GPU_ERROR: &str = "SIDBASE_GPU_ERROR";

// The libraries winit loads as the window opens, each with the Debian package it comes in. The X11
// ones are an X11 display's alone; libxkbcommon is either kind's.
const WINDOW_LIBS: [(&str, &str); 6] = [
    ("libX11.so.6", "libx11-6"),
    ("libXcursor.so.1", "libxcursor1"),
    ("libX11-xcb.so.1", "libx11-xcb1"),
    ("libXi.so.6", "libxi6"),
    ("libxkbcommon.so.0", "libxkbcommon0"),
    ("libxkbcommon-x11.so.0", "libxkbcommon-x11-0"),
];

// OpenGL's, the same way: GLX, and EGL, which glutin takes under Wayland and where GLX gives nothing.
const GL_LIBS: [(&str, &str); 2] = [("libGL.so.1", "libgl1"), ("libEGL.so.1", "libegl1")];

/// Before the window opens: a panic on the way to it gets what the terminal can say about it, after
/// the panic's own message.
pub fn watch() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        hook(info);
        let text = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        if refused_swap(&text) {
            eprintln!("display: this OpenGL refuses the swap interval SIDbase asks for: start SIDbase with SIDBASE_VSYNC=off");
        } else if !UP.load(Ordering::Relaxed) {
            window_failed();
        }
    }));
}

/// `eframe::run_native` failed. Before the window was up, the terminal gets what can be said about
/// it -- unless it was OpenGL that did not start on the graphics card: then SIDbase starts again in
/// software, and this does not return.
pub fn failed(e: &eframe::Error) {
    if UP.load(Ordering::Relaxed) {
        return;
    }
    match e {
        eframe::Error::NoGlutinConfigs(_, err) => gl_failed(&err.to_string()),
        eframe::Error::Glutin(err) => gl_failed(&err.to_string()),
        eframe::Error::OpenGL(err) => gl_failed(&err.to_string()),
        eframe::Error::Winit(_) | eframe::Error::WinitEventLoop(_) => window_failed(),
        _ => {}
    }
}

/// The window's OpenGL is up. Where it draws without the graphics card: why, for the status bar.
pub fn window_up(gl: Option<&eframe::glow::Context>) -> Option<String> {
    use eframe::glow::HasContext as _;
    UP.store(true, Ordering::Relaxed);
    // SAFETY: a query on the context eframe has just made current
    let renderer = unsafe { gl?.get_parameter_string(eframe::glow::RENDERER) };
    if !software(&renderer) {
        return None;
    }
    let why = match std::env::var(GPU_ERROR) {
        Ok(e) => format!("OpenGL did not start on the graphics card ({e})"),
        Err(_) if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some() => "LIBGL_ALWAYS_SOFTWARE asks for it".to_string(),
        Err(_) => format!("this display's OpenGL, {renderer}, does not use the graphics card"),
    };
    eprintln!("display: drawing in software, on the processor alone: {why}");
    Some(format!("Drawing in software: {why}."))
}

// Mesa's software renderers, by the name OpenGL gives them: llvmpipe, softpipe, and older Mesa's
// swrast. A graphics card's driver can have "LLVM" in its name too (radeonsi's does).
fn software(renderer: &str) -> bool {
    let r = renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast", "software rasterizer"].iter().any(|s| r.contains(s))
}

// Mesa 18.3's software GLX refuses the swap interval asked for with vsync on, and winit turns the X
// error that leaves into a panic once the window is mapped: after the window's OpenGL is up.
fn refused_swap(panic: &str) -> bool {
    panic.contains("GLXBadContextTag")
}

// OpenGL did not start: again, once, on Mesa's software renderer, its frames paced by SIDbase rather
// than by a swap interval, which a software swap does not keep (and Mesa 18.3's refuses). Returns
// only where that start could not be made, or was in software already -- as the one made again is.
fn gl_failed(why: &str) {
    let software = std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some();
    if !software {
        eprintln!("display: OpenGL did not start on the graphics card ({why}): starting again in software");
        let err = match std::env::current_exe() {
            Ok(exe) => std::process::Command::new(exe).args(std::env::args_os().skip(1))
                .env("LIBGL_ALWAYS_SOFTWARE", "1").env("SIDBASE_VSYNC", "off").env(GPU_ERROR, why).exec(),
            Err(err) => err,
        };
        eprintln!("display: SIDbase could not start again: {err}");
    }
    let missing = unloadable(if wayland() { &GL_LIBS[1..] } else { &GL_LIBS });
    if !missing.is_empty() {
        eprintln!("{}", missing_line("OpenGL", &missing));
    }
    let mesa = if wayland() { "libegl-mesa0" } else { "libglx-mesa0" };
    eprintln!("display: OpenGL did not start{} ({why}). SIDbase needs OpenGL 2.1 or OpenGL ES 2.0, from the graphics \
               card's driver or from Mesa's software renderer. On Debian and Ubuntu: apt install libgl1-mesa-dri:{a} {mesa}:{a}",
              if software { " in software" } else { "" }, a = deb_arch());
}

// The window did not open: no display to open it on, one that cannot be reached, or libraries it
// loads that are not there. x11rb speaks X11 itself, so it reaches a display without libX11.
fn window_failed() {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    if !wayland() && display.is_empty() {
        eprintln!("display: there is no display to open the window on, as neither DISPLAY nor WAYLAND_DISPLAY is set: start SIDbase from a desktop");
        return;
    }
    if !wayland() {
        if let Err(err) = x11rb::connect(None) {
            eprintln!("display: the display {display} cannot be reached: {err}");
            return;
        }
    }
    let libs: Vec<_> = WINDOW_LIBS.iter().copied().filter(|l| !wayland() || l.0 == "libxkbcommon.so.0").collect();
    let missing = unloadable(&libs);
    if !missing.is_empty() {
        eprintln!("{}", missing_line("the window", &missing));
    }
}

// Whether winit opens the window under Wayland, as it decides that: an empty variable is unset.
fn wayland() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
}

// Those of `libs` the loader cannot load, by the name winit and glutin ask for.
fn unloadable(libs: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    libs.iter().copied().filter(|&(lib, _)| {
        let Ok(name) = CString::new(lib) else { return false };
        // SAFETY: a library the loader has is opened and at once let go again
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
        if !handle.is_null() {
            unsafe { libc::dlclose(handle) };
        }
        handle.is_null()
    }).collect()
}

// The terminal's line for libraries that could not be loaded: their files, which any system knows
// them by, and the apt line for Debian and Ubuntu, for this program's architecture -- a system whose
// own is another (a 32-bit one running this 64-bit program) has none of them for it.
fn missing_line(what: &str, libs: &[(&str, &str)]) -> String {
    let files: Vec<&str> = libs.iter().map(|l| l.0).collect();
    let files = match files.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    let packages: Vec<String> = libs.iter().map(|l| format!("{}:{}", l.1, deb_arch())).collect();
    format!("display: {what} needs {files}, which could not be loaded. On Debian and Ubuntu: apt install {}", packages.join(" "))
}

// This program's architecture, as Debian names it.
fn deb_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "x86" => "i386",
        "aarch64" => "arm64",
        other => other,
    }
}

