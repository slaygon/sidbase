// Native Instruments KONTROL keyboards' transport buttons. They reach the computer as USB HID
// reports and on no MIDI port: NI's own software turns them into a DAW port for Cubase and the
// like, and SIDbase reads them itself instead, the same on every system and with nothing of NI's
// needed. A thread reads the reports and queues each button pressed for the UI, which drains the
// queue once a frame, as `midi.rs` does its messages. Only a keyboard whose report has been read
// off the device is known; any other NI keyboard is named in the log and left alone.

use std::sync::{Arc, Mutex};

/// What a KONTROL button asks of the transport.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Play,
    Stop,
    Rec,
    Loop,
    Metro,
}

/// Native Instruments' USB vendor id.
const NI: u16 = 0x17cc;

/// A keyboard's input report 1 as read off the device: each button's byte and bit.
struct Model {
    product: u16,
    name: &'static str,
    buttons: &'static [(Button, usize, u8)],
}

// The M32's and the A25's buttons, as both devices report them: after the report id 1, a bit each in
// bytes 1-3 -- Loop and Metro in byte 1, Play, Rec and Stop in byte 2 -- on the same bits for all 21
// of them. The reports differ only past those: the M32's is 38 bytes with its dial in byte 24, the
// A25's 30 with its dial in byte 28.
const M32_A25: &[(Button, usize, u8)] = &[(Button::Loop, 1, 0x40), (Button::Metro, 1, 0x80), (Button::Play, 2, 0x02),
                                          (Button::Rec, 2, 0x04), (Button::Stop, 2, 0x08)];

const MODELS: &[Model] = &[
    Model { product: 0x1860, name: "KOMPLETE KONTROL M32", buttons: M32_A25 },
    Model { product: 0x1730, name: "KOMPLETE KONTROL A25", buttons: M32_A25 },
];

/// The buttons a report finds down that the report before it had up: a press, never a hold or a
/// release. Report 1 alone carries them.
fn pressed(m: &Model, was: &[u8], now: &[u8]) -> Vec<Button> {
    let down = |r: &[u8], at: usize, bit: u8| r.first() == Some(&1) && r.get(at).is_some_and(|b| b & bit != 0);
    m.buttons.iter().filter(|&&(_, at, bit)| down(now, at, bit) && !down(was, at, bit)).map(|b| b.0).collect()
}

pub struct Kontrol {
    queue: Arc<Mutex<Vec<Button>>>,
}

impl Kontrol {
    /// Starts the reader, which looks for a known keyboard every two seconds while it has none
    /// open, so one plugged in later is found and one pulled out is let go.
    pub fn start(ctx: &egui::Context) -> Kontrol {
        let queue = Arc::new(Mutex::new(Vec::new()));
        {
            let (q, c) = (queue.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name("kontrol".into()).spawn(move || run(&q, &c));
        }
        Kontrol { queue }
    }

    pub fn drain(&self) -> Vec<Button> {
        std::mem::take(&mut *self.queue.lock().unwrap())
    }
}

fn run(queue: &Mutex<Vec<Button>>, ctx: &egui::Context) {
    let mut api = match hidapi::HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("kontrol: no HID access ({e}), so a KONTROL keyboard's buttons do nothing");
            return;
        }
    };
    // what the log has said, once each: keyboards it does not know, and ones it could not open
    let (mut unknown, mut refused): (Vec<u16>, Vec<u16>) = (Vec::new(), Vec::new());
    loop {
        let mut open = None;
        if api.reset_devices().and_then(|_| api.add_devices(NI, 0)).is_ok() {
            for d in api.device_list() {
                let p = d.product_id();
                match MODELS.iter().find(|m| m.product == p) {
                    Some(m) if open.is_none() => match d.open_device(&api) {
                        Ok(dev) => open = Some((m, dev)),
                        Err(e) if !refused.contains(&p) => {
                            // on Linux, a /dev/hidraw device the user may not read
                            eprintln!("kontrol: {} is there but cannot be opened ({e})", m.name);
                            refused.push(p);
                        }
                        Err(_) => {}
                    },
                    Some(_) => {}
                    None if !unknown.contains(&p) => {
                        eprintln!("kontrol: {} ({NI:04x}:{p:04x}) -- its buttons are not known yet",
                                  d.product_string().unwrap_or("a Native Instruments device"));
                        unknown.push(p);
                    }
                    None => {}
                }
            }
        }
        if let Some((m, dev)) = open {
            eprintln!("kontrol: {} -- its Play, Stop, Rec, Loop and Metro drive the transport", m.name);
            let (mut was, mut buf) = (Vec::new(), [0u8; 64]);
            loop {
                match dev.read_timeout(&mut buf, 500) {
                    Ok(n) if n > 0 && buf[0] == 1 => {
                        let hit = pressed(m, &was, &buf[..n]);
                        was = buf[..n].to_vec();
                        if !hit.is_empty() {
                            queue.lock().unwrap().extend(hit);
                            ctx.request_repaint();
                        }
                    }
                    Ok(_) => {}
                    // pulled out: let go, and look for it again
                    Err(_) => break,
                }
            }
            eprintln!("kontrol: {} let go", m.name);
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

