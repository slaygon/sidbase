// MIDI controller input: the input ports the editor listens to, each connected on its own, parsed
// into the messages the editor acts on and queued for the UI with the name of the port they came
// from; the UI drains the queue once a frame. The callback runs on midir's own thread: a key that
// only plays, and the wheel, are played there and then (`live::midi_in`), so they wait for no frame;
// everything else a message can mean (a learned knob, a key learned onto a control) waits for the
// UI, where that state lives.

use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Msg {
    NoteOn(u8, u8),  // (channel, note); a note-on at velocity 0 arrives as NoteOff
    NoteOff(u8, u8),
    Cc(u8, u8, u8),  // (channel, controller, value)
    Bend(u8, i16),   // (channel, -8192..8191, 0 = centred)
    // MIDI's own transport, one byte on no channel: what an Edirol PCR's transport buttons send as
    // it powers up
    Start,
    Continue,
    Stop,
}

pub struct Midi {
    conns: Vec<(Arc<str>, Conn)>,
    // each message with the moment it arrived, which a take places a note by, and whether
    // `live::midi_in` played it already: the UI drains the queue once a frame
    queue: Arc<Mutex<Vec<(Arc<str>, Msg, std::time::Instant, bool)>>>,
    // the ports the last scan found, listened to or not
    pub found: Vec<String>,
    // The one client the ports are looked at through. The editor looks every second or so, and on
    // macOS a client disposed of while it is the program's only one can take the MIDI server down,
    // after which no client can be made at all.
    looker: Option<midir::MidiInput>,
}

type Conn = midir::MidiInputConnection<()>;

// A port's name without the ALSA sequencer address midir ends it with ("KeyStep:KeyStep MIDI 1
// 20:0"): the client number is handed out in plug order, so the same device comes back under
// another one after a replug or a reboot.
pub fn port_stem(name: &str) -> &str {
    let addr = |a: &str| a.split_once(':').is_some_and(|(c, p)| {
        !c.is_empty() && !p.is_empty() && c.bytes().chain(p.bytes()).all(|b| b.is_ascii_digit())
    });
    match name.rsplit_once(' ') {
        Some((stem, a)) if addr(a) => stem,
        _ => name,
    }
}

// Which of the `known` names each `found` port is: its own name, or else the first known one with
// the same stem that no found port carries and no earlier port took. None is a port seen for the
// first time.
pub fn adopt(known: &[String], found: &[String]) -> Vec<Option<usize>> {
    let mut taken: Vec<usize> = found.iter().filter_map(|f| known.iter().position(|k| k == f)).collect();
    found.iter().map(|f| {
        if let Some(i) = known.iter().position(|k| k == f) {
            return Some(i);
        }
        let i = (0..known.len()).find(|i| !taken.contains(i) && port_stem(&known[*i]) == port_stem(f))?;
        taken.push(i);
        Some(i)
    }).collect()
}

fn parse(b: &[u8]) -> Option<Msg> {
    let (&st, rest) = b.split_first()?;
    match st {
        0xfa => return Some(Msg::Start),
        0xfb => return Some(Msg::Continue),
        0xfc => return Some(Msg::Stop),
        _ => {}
    }
    let ch = st & 0x0f;
    match (st & 0xf0, rest) {
        (0x90, &[n, v, ..]) if v > 0 => Some(Msg::NoteOn(ch, n & 0x7f)),
        (0x90, &[n, _, ..]) | (0x80, &[n, _, ..]) => Some(Msg::NoteOff(ch, n & 0x7f)),
        (0xb0, &[c, v, ..]) => Some(Msg::Cc(ch, c & 0x7f, v & 0x7f)),
        (0xe0, &[lo, hi, ..]) => Some(Msg::Bend(ch, (((hi & 0x7f) as i16) << 7 | (lo & 0x7f) as i16) - 8192)),
        _ => None,
    }
}

impl Midi {
    pub fn new() -> Midi {
        Midi {
            conns: Vec::new(),
            queue: Arc::new(Mutex::new(Vec::new())),
            found: Vec::new(),
            looker: None,
        }
    }

    // Every input port the host offers now, except ALSA's "Midi Through" loopback.
    pub fn scan(&mut self) -> Vec<String> {
        if self.looker.is_none() {
            self.looker = midir::MidiInput::new("SIDbase").ok();
        }
        self.looker.as_ref()
            .map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|n| !n.contains("Midi Through"))
            .collect()
    }

    // Listens to one port. One that refuses is skipped, not fatal: the editor runs the same with
    // no MIDI at all.
    pub fn connect(&mut self, ctx: &egui::Context, name: &str) {
        if self.listening(name) {
            return;
        }
        // one MidiInput per connection: connect() consumes it
        let Ok(mi) = midir::MidiInput::new("SIDbase") else { return };
        let Some(port) = mi.ports().into_iter().find(|p| mi.port_name(p).ok().as_deref() == Some(name)) else { return };
        let tag: Arc<str> = name.into();
        let (q, c, t) = (self.queue.clone(), ctx.clone(), tag.clone());
        let conn = mi.connect(&port, "SIDbase in", move |_, bytes, _| {
            if let Some(m) = parse(bytes) {
                let at = std::time::Instant::now();
                let played = super::live::midi_in(&t, m, at);
                q.lock().unwrap().push((t.clone(), m, at, played));
                if matches!(m, Msg::NoteOn(..) | Msg::NoteOff(..)) {
                    WAITING.store(true, std::sync::atomic::Ordering::Release);
                }
                c.request_repaint();
            }
        }, ());
        if let Ok(conn) = conn {
            self.conns.push((tag, conn));
        }
    }

    // Closes every port. Windows' driver lets one program at a time open a device, so a port the
    // editor stops listening to is closed, not just ignored.
    pub fn close(&mut self) {
        self.conns.clear();
    }

    pub fn listening(&self, name: &str) -> bool {
        self.conns.iter().any(|c| &*c.0 == name)
    }

    pub fn ports(&self) -> Vec<&str> {
        self.conns.iter().map(|c| &*c.0).collect()
    }

    pub fn drain(&self) -> Vec<(Arc<str>, Msg, std::time::Instant, bool)> {
        WAITING.store(false, std::sync::atomic::Ordering::Release);
        std::mem::take(&mut *self.queue.lock().unwrap())
    }
}

/// A key's message is in the queue that no frame has drained yet: a frame waiting out its pace
/// stops waiting for it (main.rs `pace`), so a key from a controller is played this frame rather
/// than up to a refresh later. A wheel or a knob, which streams messages while it moves, keeps the
/// frames paced. Cleared before the queue is taken, so a key arriving in between is drained with it
/// or sets this again.
pub static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

