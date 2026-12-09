// Release Windows builds are GUI-subsystem apps, so launching does not flash a console window.
// Debug keeps the console so eprintln diagnostics stay visible.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod startup;

use app::Editor;
use eframe::egui;

impl eframe::App for Editor {
    // This egui's App hands us the root Ui directly (no update(&Context)).
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // A frame's first pass only: egui runs ui() again within the frame for a sizing pass,
        // and a second wait would cost that frame a whole refresh. A frame carrying a key, down or
        // up, does not wait at all: the key is what it is for. A key going up ends the wait too, but
        // is read only in the frame after, which would otherwise hold a note's end to the tick.
        if ui.ctx().current_pass_index() == 0 {
            if !ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. }))) {
                pace();
            }
            #[cfg(target_os = "linux")]
            software_watch(ui.input(|i| i.focused));
            // F11 as it ships: full screen on / off -- like every shortcut, not while a text field holds
            // the keyboard. Shift+F11 is the page filling the window, the editor's own (app.rs).
            // Nor while the Input tab's Listen waits for a key: the key is the Listen's.
            if !ui.ctx().egui_wants_keyboard_input() && !self.listening() && ui.input(|i| app::keys::hit_key(i, app::MidiTarget::FullScreen)) {
                let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
        }
        self.draw(ui);
        // A window with the focus repaints continuously rather than only at mouse or keyboard input,
        // at the pace above or the swap's vblank: what changes between inputs -- a click on a shadow
        // note that opens its clip a moment later, the wave at the foot -- is drawn with no request
        // of its own.
        if ui.input(|i| i.focused) {
            ui.ctx().request_repaint();
        }
    }

    // Run before every `ui`, and on its own, at most every 100 ms when asked to repaint, for a window
    // that is not shown, which runs no `ui` at all.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            self.hidden_pass(ctx);
        }
    }

    // A right-click on a menu's entry acts as a left-click (app::menu_right_clicks), decided before
    // egui reads the input; and the keys pressed in the transport's window join this window's.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        app::menu_right_clicks(ctx, raw_input);
        app::window_keys(raw_input);
    }

    // The default clear is semi-transparent (alpha 180), so the framebuffer never fully
    // clears and stale pixels smear/trail on resize. Clear opaque to the app ground colour.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        app::pal().window.to_normalized_gamma_f32()
    }

    // editor.txt's lines still waiting out their second (Editor::keep_prefs), and the copy of the
    // song kept against a crash, which a clean exit takes away. The Linux build runs eframe's glow
    // renderer, whose exit hook takes the GL context; the others run wgpu.
    #[cfg(target_os = "linux")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_prefs();
        self.end_recovery();
    }
    #[cfg(not(target_os = "linux"))]
    fn on_exit(&mut self) {
        self.flush_prefs();
        self.end_recovery();
    }
}

/// The refresh period SIDbase paces its own frames to while the swap does not wait for vblank
/// (see main); None while the swap does.
static PACE: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();

// The same for drawing in software whose swap turned out not to wait (`software_watch`), in
// nanoseconds: 0 until then.
static SOFTWARE_PACE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// Start the frame on the next tick of a fixed grid at the monitor's refresh, where a vsync'd
// swap would have released it -- and without which a repainting egui free-runs a core. A key or a
// MIDI message arriving meanwhile ends the wait: winit hands the window its events only between
// frames, so a waiting frame would hold a key back for up to a refresh, where a key is wanted heard
// in under 10 ms. The frame draws at once -- a MIDI message is read in it, a key in the next,
// which does not wait (`ui`).
fn pace() {
    let software = || match SOFTWARE_PACE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        ns => Some(std::time::Duration::from_nanos(ns)),
    };
    let Some(period) = PACE.get().copied().flatten().or_else(software) else { return };
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let origin = *ORIGIN.get_or_init(std::time::Instant::now);
    let p = period.as_secs_f64();
    let next = origin + std::time::Duration::from_secs_f64(((origin.elapsed().as_secs_f64() / p).floor() + 1.0) * p);
    while let Some(left) = next.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero()) {
        if app::midi::WAITING.load(std::sync::atomic::Ordering::Acquire) || key_moved() {
            return;
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(1)));
    }
}

#[cfg(target_os = "linux")]
static KEYS: std::sync::OnceLock<Option<x11pace::KeyWatch>> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
fn key_moved() -> bool {
    KEYS.get().and_then(Option::as_ref).is_some_and(|k| k.moved())
}
#[cfg(target_os = "windows")]
fn key_moved() -> bool {
    winpace::key_waiting()
}
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn key_moved() -> bool {
    false
}

// Drawing in software with frames not paced yet: the refresh, and the frames drawn since the window
// last took the focus or the last second's count.
#[cfg(target_os = "linux")]
static SOFTWARE: std::sync::Mutex<Option<(f64, std::time::Instant, u32)>> = std::sync::Mutex::new(None);

// A software renderer's swap may wait for vblank (Mesa's through the Present extension) or not (Mesa's
// put to the window with XPutImage), and where it does not, a window with the focus, which repaints
// every frame, draws as often as every core the renderer takes allows. A second with a tenth more
// frames than the refresh is a swap that does not wait, and frames are paced from then on as under a
// compositor. A swap that does wait is left to it: paced as well, a frame would wait twice.
#[cfg(target_os = "linux")]
fn software_watch(focused: bool) {
    let mut watch = SOFTWARE.lock().unwrap();
    let Some((hz, from, frames)) = watch.as_mut() else { return };
    let hz = *hz;
    if !focused {
        (*from, *frames) = (std::time::Instant::now(), 0);
        return;
    }
    *frames += 1;
    let t = from.elapsed().as_secs_f64();
    if t < 1.0 {
        return;
    }
    if *frames as f64 > hz * 1.1 * t {
        SOFTWARE_PACE.store((1e9 / hz).round() as u64, std::sync::atomic::Ordering::Relaxed);
        KEYS.get_or_init(x11pace::KeyWatch::open);
        eprintln!("display: the software swap does not wait for vblank, frames paced at {hz:.3} Hz");
        *watch = None;
    } else {
        (*from, *frames) = (std::time::Instant::now(), 0);
    }
}

#[cfg(target_os = "linux")]
mod x11pace {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::randr::{ConnectionExt as _, ModeFlag};
    use x11rb::protocol::xproto::ConnectionExt as _;

    /// On an X11 display (not under Wayland, which winit prefers when it is there): whether a
    /// compositing manager runs, and the primary monitor's refresh in Hz.
    pub fn probe() -> Option<(bool, Option<f64>)> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let cm = conn.intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes()).ok()?.reply().ok()?.atom;
        let composited = conn.get_selection_owner(cm).ok()?.reply().ok()?.owner != x11rb::NONE;
        Some((composited, refresh_hz(&conn, conn.setup().roots[screen].root)))
    }

    /// Ask the compositor to keep compositing `window` even full screen
    /// (_NET_WM_BYPASS_COMPOSITOR = 2, "do not bypass"): unredirected, the paced swap would tear.
    pub fn keep_composited(window: u32) {
        use x11rb::protocol::xproto::{AtomEnum, PropMode};
        use x11rb::wrapper::ConnectionExt as _;
        let Ok((conn, _)) = x11rb::connect(None) else { return };
        let Some(atom) = conn.intern_atom(false, b"_NET_WM_BYPASS_COMPOSITOR").ok().and_then(|c| c.reply().ok()) else { return };
        let _ = conn.change_property32(PropMode::REPLACE, window, atom.atom, AtomEnum::CARDINAL, &[2]);
        // a round trip, so the property is set before this connection closes
        let _ = conn.get_input_focus().map(|c| c.reply());
    }

    /// A connection of SIDbase's own that hears every key go down or up on the display as it
    /// happens (XInput2 raw events, on the root window, whatever has the focus): the window's own
    /// connection is read by winit between frames only, and the X socket alone also wakes for
    /// every move of the mouse, which would end every paced wait (`pace`).
    pub struct KeyWatch(x11rb::rust_connection::RustConnection);

    impl KeyWatch {
        pub fn open() -> Option<Self> {
            use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
            let (conn, screen) = x11rb::connect(None).ok()?;
            let root = conn.setup().roots[screen].root;
            conn.xinput_xi_query_version(2, 0).ok()?.reply().ok()?;
            let mask = EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE] };
            conn.xinput_xi_select_events(root, &[mask]).ok()?.check().ok()?;
            Some(KeyWatch(conn))
        }

        /// Whether a key has gone down or up since the last call.
        pub fn moved(&self) -> bool {
            let mut any = false;
            while let Ok(Some(e)) = self.0.poll_for_event() {
                any |= matches!(e, x11rb::protocol::Event::XinputRawKeyPress(_) | x11rb::protocol::Event::XinputRawKeyRelease(_));
            }
            any
        }
    }

    // The _current query: the plain one re-probes every output, itself a long X server stall.
    fn refresh_hz(conn: &impl x11rb::connection::Connection, root: u32) -> Option<f64> {
        let res = conn.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
        let primary = conn.randr_get_output_primary(root).ok()?.reply().ok()?.output;
        for out in std::iter::once(primary).chain(res.outputs.iter().copied()).filter(|&o| o != x11rb::NONE) {
            let crtc = conn.randr_get_output_info(out, res.config_timestamp).ok()?.reply().ok()?.crtc;
            if crtc == x11rb::NONE {
                continue;
            }
            let mode = conn.randr_get_crtc_info(crtc, res.config_timestamp).ok()?.reply().ok()?.mode;
            let m = res.modes.iter().find(|m| m.id == mode)?;
            let mut hz = m.dot_clock as f64 / (m.htotal as f64 * m.vtotal as f64);
            if m.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
                hz /= 2.0;
            }
            if m.mode_flags.contains(ModeFlag::INTERLACE) {
                hz *= 2.0;
            }
            return (20.0..=500.0).contains(&hz).then_some(hz);
        }
        None
    }
}

#[cfg(target_os = "windows")]
mod winpace {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn GetQueueStatus(flags: u32) -> u32;
        fn GetDC(window: *mut c_void) -> *mut c_void;
        fn ReleaseDC(window: *mut c_void, dc: *mut c_void) -> i32;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn GetDeviceCaps(dc: *mut c_void, index: i32) -> i32;
    }
    const QS_KEY: u32 = 0x0001;
    const VREFRESH: i32 = 116;

    /// Whether a key message waits in this thread's queue -- the window's, the thread that paces --
    /// for winit to read after the frame. The high word is what the queue holds now.
    pub fn key_waiting() -> bool {
        // SAFETY: a plain Win32 query of the calling thread's own queue.
        unsafe { (GetQueueStatus(QS_KEY) >> 16) & QS_KEY != 0 }
    }

    /// The primary display's refresh in Hz; None where the driver gives its default (0 or 1).
    pub fn refresh_hz() -> Option<f64> {
        // SAFETY: the screen's device context, asked one value and released.
        let hz = unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let hz = GetDeviceCaps(dc, VREFRESH);
            ReleaseDC(std::ptr::null_mut(), dc);
            hz
        };
        (20..=500).contains(&hz).then_some(hz as f64)
    }
}

/// `--import <in> <out> [--multiplier=N] [--subtune=N]`: run an importer and write the SaveFile,
/// without opening a window, so a script can import songs with the editor's binary alone and no
/// interpreter, which the shipped Windows build does not have.
///
/// Returns Some(exit code) when it handled the arguments, None to carry on into the GUI.
fn run_import() -> Option<i32> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if !argv.iter().any(|a| a == "--import") {
        return None;
    }
    let flag = |k: &str| -> Option<u64> {
        argv.iter().find_map(|a| a.strip_prefix(k).map(|v| v.parse().ok())).flatten()
    };
    let pos: Vec<&String> = argv.iter().filter(|a| !a.starts_with("--")).collect();
    if pos.len() != 2 {
        eprintln!("usage: sidbase --import <song.sng|.sf2|.swm> <out.sidbase> \
[--multiplier=N] [--subtune=N]");
        return Some(2);
    }
    let raw = match std::fs::read(pos[0]) {
        Ok(r) => r,
        Err(e) => { eprintln!("{}: {e}", pos[0]); return Some(2); }
    };
    let opts = sidcore::import::Options {
        subtune: flag("--subtune=").unwrap_or(0) as usize,
        multiplier: flag("--multiplier=").map(|v| v as u32),
        goc_filt_stop: std::env::var("GOC_FILT_STOP").as_deref() == Ok("1"),
    };
    let what = sidcore::import::detect(&raw).map_or("unknown", |f| f.name());
    match sidcore::import::import(&raw, &opts) {
        Err(e) => { eprintln!("{}: {e}", pos[0]); Some(1) }
        Ok((v, notes)) => match std::fs::write(pos[1], serde_json::to_string(&v).unwrap()) {
            Err(e) => { eprintln!("{}: {e}", pos[1]); Some(2) }
            Ok(()) => {
                for (tag, list) in [("LOST", &notes.lost), ("CHANGED", &notes.changed)] {
                    for n in list {
                        println!("  {tag}: {}", n.line());
                    }
                }
                println!("{} -> {} ({what})", pos[0], pos[1]);
                Some(0)
            }
        },
    }
}

fn main() {
    // Handled before any window is created, so the binary doubles as the importer CLI.
    if let Some(code) = run_import() {
        std::process::exit(code);
    }
    // SIDBASE_SILENT=1 opens no audio device, the engine and its transport running on a clock of
    // their own: an editor driven by a script presses play, and must not touch the audio of the
    // machine it runs on.
    if std::env::var_os("SIDBASE_SILENT").is_some() {
        sidcore::set_no_device(true);
    }
    if std::env::var_os("SB_DEBUG").is_some() {
        app::SB_DEBUG.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(target_os = "linux")]
    startup::watch();
    // glow on Linux (clean X11 window resize), wgpu elsewhere (Metal on macOS, DXGI on Windows).
    // Each Renderer variant only exists where its backend is compiled, so the pick is cfg-gated.
    #[cfg(target_os = "linux")]
    let renderer = eframe::Renderer::Glow;
    #[cfg(not(target_os = "linux"))]
    let renderer = eframe::Renderer::Wgpu;
    // Under an X11 compositor the swap does not wait for vblank and SIDbase paces its own
    // frames: the compositor already syncs, and a swap that waits as well has the NVIDIA X
    // server stall every client behind it, the compositor included.
    // SIDBASE_VSYNC=on|off overrides the check. Mesa 18.3 (Debian 10) refuses glutin's
    // swap-interval request, and winit reports the queued GLXBadContextTag as a panic the
    // moment the window is mapped -- SIDBASE_NO_VSYNC=1 skips the request, paced the same.
    #[cfg(target_os = "linux")]
    let (glow_options, hz) = {
        let x11 = x11pace::probe();
        let hz = x11.and_then(|x| x.1).unwrap_or(60.0);
        let paced = match std::env::var("SIDBASE_VSYNC").as_deref() {
            Ok("on") => false,
            Ok("off") => true,
            _ => std::env::var_os("SIDBASE_NO_VSYNC").is_some() || x11.is_some_and(|x| x.0),
        };
        PACE.set(paced.then(|| std::time::Duration::from_secs_f64(1.0 / hz))).ok();
        if paced {
            eprintln!("display: swap without vsync, frames paced at {hz:.3} Hz");
            KEYS.set(x11pace::KeyWatch::open()).ok();
        }
        (eframe::egui_glow::GlowConfiguration { vsync: !paced, ..Default::default() }, hz)
    };
    // On Windows SIDbase always paces its own frames, wgpu's swap neither waiting for vblank nor
    // queueing a second frame: a swap that waits holds the next frame, and the keys and MIDI notes
    // it reads, back by up to a refresh. SIDBASE_VSYNC=on keeps the vblank wait.
    #[cfg(target_os = "windows")]
    let wgpu_options = {
        let paced = std::env::var("SIDBASE_VSYNC").as_deref() != Ok("on");
        let hz = winpace::refresh_hz().unwrap_or(60.0);
        PACE.set(paced.then(|| std::time::Duration::from_secs_f64(1.0 / hz))).ok();
        let mut w = eframe::WgpuConfiguration::default();
        if paced {
            eprintln!("display: swap without vsync, frames paced at {hz:.3} Hz");
            w.surface = eframe::SurfaceConfig { present_mode: eframe::wgpu::PresentMode::AutoNoVsync, desired_maximum_frame_latency: Some(1) };
        }
        w
    };
    // Making its device, wgpu compiles a compute shader of its own, which checks the arguments of
    // indirect draws, and the Metal shader compiler for Intel graphics on macOS 10.14 crashes on
    // it: the editor then ends as it starts, with "Parent device is lost". Nothing here draws
    // indirectly, so the check is left out.
    #[cfg(target_os = "macos")]
    let wgpu_options = {
        let mut w = eframe::WgpuConfiguration::default();
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(new) = &mut w.wgpu_setup {
            new.instance_descriptor.flags.remove(eframe::wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL);
        }
        w
    };
    // Window/taskbar icon. eframe already carries the png decoder (its own image dependency
    // is not optional), so this costs no dependency. A failure here is not worth aborting a
    // launch over -- the window just keeps the toolkit's default icon.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../icons/sidbase.png"));
    if let Err(e) = &icon {
        eprintln!("app icon: {e}");
    }
    let opts = eframe::NativeOptions {
        // 1440 tall so the main output wave at the foot of the window is on screen at
        // startup; below that the bottom band is cut off. The size the window was left at, where
        // editor.txt has one. Never smaller than `WINDOW_MIN`, so no resize loses the window.
        viewport: {
            let vb = egui::ViewportBuilder::default().with_inner_size(app::saved_window_size().unwrap_or([1920.0, 1440.0]))
                .with_min_inner_size(app::WINDOW_MIN);
            match icon {
                Ok(icon) => vb.with_icon(icon),
                Err(_) => vb,
            }
        },
        renderer,
        #[cfg(target_os = "linux")]
        glow_options,
        #[cfg(not(target_os = "linux"))]
        wgpu_options,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    macos::accept_files();
    let app = Box::new(|_cc: &eframe::CreationContext<'_>| -> Result<Box<dyn eframe::App>, _> {
        #[cfg(target_os = "linux")]
        if PACE.get().copied().flatten().is_some() {
            use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
            match _cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Xlib(h)) => x11pace::keep_composited(h.window as u32),
                Ok(RawWindowHandle::Xcb(h)) => x11pace::keep_composited(h.window.get()),
                _ => {}
            }
        }
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut editor = Editor::new();
        #[cfg(target_os = "linux")]
        if let Some(why) = startup::window_up(_cc.gl.as_deref()) {
            editor.drawing_in_software(why);
            if PACE.get().copied().flatten().is_none() {
                *SOFTWARE.lock().unwrap() = Some((hz, std::time::Instant::now(), 0));
            }
        }
        Ok(Box::new(editor))
    });
    let run = eframe::run_native("SIDbase", opts, app);
    if let Err(e) = &run {
        eprintln!("eframe: {e}");
        #[cfg(target_os = "linux")]
        startup::failed(e);
    }
    // Fade the output out and let it drain before we tear the audio device down, so exit
    // does not cut a live DC-biased note mid-waveform (the exit "scrunch").
    sidcore::shutdown();
    // The audio/scope threads hold C++ reSIDfp objects. std::process::exit runs libc
    // exit(), which fires atexit / C++ static destructors -- those race the still-running
    // threads ("pure virtual method called"). _exit terminates immediately without running
    // any destructors, which is what we want: let the OS reclaim everything. A start that failed
    // exits 1, for whatever started it.
    unsafe { libc_exit(i32::from(run.is_err())) };
}

extern "C" {
    #[link_name = "_exit"]
    fn libc_exit(code: i32) -> !;
}
