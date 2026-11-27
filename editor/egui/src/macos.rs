//! Files Finder hands the app: a .sidbase song dropped on its icon, double-clicked, or opened
//! with it. They arrive as an open-documents Apple Event, never in argv. AppKit's own
//! handler passes it on to the application delegate, but that delegate is winit's,
//! which panics once replaced, so the app takes the event over from AppKit instead.

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use block2::RcBlock;
use eframe::egui;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSObject,
};

// Apple Event codes from the Carbon headers. The calls that take them go through
// msg_send!, since the bindings would pull in objc2-core-services for the type names.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

/// The file Finder asked for last, until the app takes it.
static OPENED: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The app's context once it has one, so a file arriving while nothing is playing
/// wakes it rather than waiting for the next mouse move.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SIDbaseOpenDocuments"]
    struct OpenDocuments;

    impl OpenDocuments {
        #[unsafe(method(handleEvent:withReplyEvent:))]
        fn handle(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let list: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            let Some(list) = list else { return };
            // Several files at once open the first.
            // Descriptor lists count from 1.
            let first = (1..=list.numberOfItems())
                .find_map(|i| list.descriptorAtIndex(i)?.fileURLValue()?.to_file_path());
            let Some(path) = first else { return };
            *OPENED.lock().unwrap() = Some(path);
            if let Some(ctx) = CONTEXT.get() {
                ctx.request_repaint();
            }
        }
    }
);

/// Take the open-documents event over as AppKit finishes launching, which is where
/// Apple says to replace AppKit's handler: after AppKit has installed its own, and
/// before the event that launched the app arrives -- that comes ahead of
/// didFinishLaunching, and so ahead of eframe building the app.
pub fn accept_files() {
    let mtm = MainThreadMarker::new().expect("main() runs on the main thread");
    let install = RcBlock::new(move |_: NonNull<NSNotification>| {
        let handler: Retained<OpenDocuments> =
            unsafe { msg_send![super(OpenDocuments::alloc(mtm).set_ivars(())), init] };
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let _: () = unsafe {
            msg_send![
                &manager,
                setEventHandler: &*handler,
                andSelector: sel!(handleEvent:withReplyEvent:),
                forEventClass: CORE_EVENT_CLASS,
                andEventID: OPEN_DOCUMENTS
            ]
        };
        // The manager does not retain its handlers; this one lasts as long as the app.
        std::mem::forget(handler);
    });
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &install,
        )
    };
    std::mem::forget(observer);
}

/// The file Finder handed over since the last call, if any.
pub fn take_opened(ctx: &egui::Context) -> Option<PathBuf> {
    CONTEXT.get_or_init(|| ctx.clone());
    OPENED.lock().unwrap().take()
}
