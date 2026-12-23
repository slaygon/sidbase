//! USBSID-Pico: SID chips on USB, written at the cycles the emulated chip is written at.
//!
//! The board's vendor interface takes packets of at most 64 bytes. A packet's first byte says what
//! follows in its top two bits -- $00 plain writes, $40 a read, $80 timed writes, $C0 a command --
//! and in its low six counts the bytes after it, or names the command. A timed write is (register,
//! value, gap high, gap low): the board waits gap + 1 cycles of its own clock after the write before
//! it and then makes it, so a stream keeps its spacing exactly for as long as the board has the next
//! write in hand. Registers $00-$1F reach its first SID, $20-$3F its second, and so on up to four.
//!
//! It holds a few packets and NAKs the next until it takes one to play, which paces a stream and says
//! where the board stands: when a transfer completes, the board has just started a packet some way
//! before it (`AHEAD`, `Tracker`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use nusb::transfer::{Buffer, Bulk, ControlOut, ControlType, In, Out, Recipient, TransferError};
use nusb::MaybeFuture;

const VENDOR: u16 = 0xcafe;
const PRODUCT: u16 = 0x4011;
const INTERFACE: u8 = 4;
const EP_OUT: u8 = 0x04;
const EP_IN: u8 = 0x84;

const WRITE: u8 = 0x00;
const TIMED: u8 = 0x80;
const COMMAND: u8 = 0xc0;
const RESET_SID: u8 = 14;
const CONFIG: u8 = 18;

const READ_SOCKETCFG: u8 = 0x37;
const READ_NUMSIDS: u8 = 0x39;
const READ_CONFIGACK: u8 = 0x3f;
const SET_CLOCK: u8 = 0x50;
const GET_CLOCK: u8 = 0x57;
// The board's clock table: default, PAL, NTSC, Drean, NTSC2.
const CLOCK_PAL: u8 = 1;

/// Timed writes a packet holds: four bytes each after its first.
pub const WRITES_PER_PACKET: usize = 15;
/// The longest gap a timed write can say: 16 bits, as the board counts them (gap + 1).
pub const MAX_GAP: u64 = 0x1_0000;
/// The register a filler writes, the first SID's $1F, which no SID has: it carries time where no
/// write does.
pub const FILLER: u8 = 0x1f;
/// Packets the board holds ahead of the one it plays when a transfer completes: its ring's eight and
/// its endpoint's one. A packet of one write holds fewer -- it frees its slot only once played -- which
/// is why the packer keeps them full (`Packer`).
pub const AHEAD: usize = 9;

const TIMEOUT: Duration = Duration::from_millis(500);

/// What the board says stands in one of its SID places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Mos6581,
    Mos8580,
    Unknown,
    Other,
}

impl Chip {
    fn from_type(t: u8) -> Chip {
        match t {
            2 => Chip::Mos8580,
            3 => Chip::Mos6581,
            0 | 1 => Chip::Unknown,
            _ => Chip::Other,
        }
    }

    /// The song's encoding of the model, `params.sid_model`'s: 1 the 6581, 2 the 8580.
    pub fn model(self) -> Option<u8> {
        match self {
            Chip::Mos6581 => Some(1),
            Chip::Mos8580 => Some(2),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Chip::Mos6581 => "6581",
            Chip::Mos8580 => "8580",
            Chip::Unknown => "unknown chip",
            Chip::Other => "not a SID",
        }
    }
}

/// Why a board could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// None is plugged in.
    NotFound,
    /// The system refused it; on Linux a udev rule gives it to the user.
    Access,
    /// Another program has it.
    Busy,
    /// It waits for its chips to be confirmed in its own configuration tool and drops every write
    /// until then. Confirming sets the sockets' voltage, so it is left to that tool.
    Unconfirmed,
    /// Its clock is locked at a rate other than PAL's.
    Clock,
    /// It has no SID of that number, from 1.
    NoSid(u8),
    /// Unplugged, or a transfer failed.
    Lost(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => write!(f, "no USBSID-Pico is plugged in"),
            Error::Access => write!(f, "the system does not let this program use the USBSID-Pico"),
            Error::Busy => write!(f, "another program is using the USBSID-Pico"),
            Error::Unconfirmed => write!(f, "the USBSID-Pico waits for its chips to be confirmed"),
            Error::Clock => write!(f, "the USBSID-Pico's clock is locked at another rate than PAL's"),
            Error::NoSid(n) => write!(f, "the USBSID-Pico has no SID {n}"),
            Error::Lost(why) => write!(f, "the USBSID-Pico stopped answering: {why}"),
        }
    }
}

fn opened(e: nusb::Error) -> Error {
    match e.kind() {
        nusb::ErrorKind::NotFound | nusb::ErrorKind::Disconnected => Error::NotFound,
        nusb::ErrorKind::PermissionDenied => Error::Access,
        nusb::ErrorKind::Busy => Error::Busy,
        _ => Error::Lost(e.to_string()),
    }
}

fn lost(e: TransferError) -> Error {
    Error::Lost(e.to_string())
}

/// The boards plugged in, as (product, serial): what a list to pick from shows.
pub fn boards() -> Vec<(String, Option<String>)> {
    let Ok(list) = nusb::list_devices().wait() else { return Vec::new() };
    list.filter(is_board)
        .map(|d| (d.product_string().unwrap_or("USBSID-Pico").to_owned(), d.serial_number().map(str::to_owned)))
        .collect()
}

// TinyUSB's own default IDs, which other firmware ships with too: the product string tells them apart.
fn is_board(d: &nusb::DeviceInfo) -> bool {
    d.vendor_id() == VENDOR && d.product_id() == PRODUCT && d.product_string().is_some_and(|p| p.contains("USBSID"))
}

/// A board, opened on its vendor interface.
pub struct Board {
    iface: nusb::Interface,
    out: nusb::Endpoint<Bulk, Out>,
    inp: nusb::Endpoint<Bulk, In>,
    pub product: String,
    pub serial: Option<String>,
    /// Its SIDs in register order: the first at $00, the next at $20.
    pub sids: Vec<Chip>,
    started: bool,
    closed: bool,
}

impl Board {
    /// The first board plugged in, its clock at PAL's.
    pub fn open() -> Result<Board, Error> {
        Board::connect(true)
    }

    /// The first board plugged in and its SIDs, read and let go: nothing on it is changed.
    pub fn look() -> Result<(String, Vec<Chip>), Error> {
        let b = Board::connect(false)?;
        Ok((b.product.clone(), b.sids.clone()))
    }

    /// Its chips reset, for a stream to begin on; closing resets them again.
    pub fn start(&mut self) -> Result<(), Error> {
        self.reset()?;
        self.started = true;
        Ok(())
    }

    fn connect(take: bool) -> Result<Board, Error> {
        let info = nusb::list_devices().wait().map_err(opened)?.find(is_board).ok_or(Error::NotFound)?;
        let device = info.open().wait().map_err(opened)?;
        let iface = device.claim_interface(INTERFACE).wait().map_err(opened)?;
        let out = iface.endpoint::<Bulk, Out>(EP_OUT).map_err(opened)?;
        let inp = iface.endpoint::<Bulk, In>(EP_IN).map_err(opened)?;
        let mut board = Board {
            iface,
            out,
            inp,
            product: info.product_string().unwrap_or("USBSID-Pico").to_owned(),
            serial: info.serial_number().map(str::to_owned),
            sids: Vec::new(),
            started: false,
            closed: false,
        };
        // CDC's "set control line state" with DTR up, which the firmware takes as a host arriving on
        // its vendor interface: until then it reads nothing there.
        board.line(true)?;
        if board.query(READ_CONFIGACK)?.first().is_some_and(|&b| b != 0) {
            return Err(Error::Unconfirmed);
        }
        // A runtime change, kept nowhere: the board's own setting comes back when it restarts. It does
        // nothing where the clock is locked, which the read after it finds.
        if take && board.query(GET_CLOCK)?.first() != Some(&CLOCK_PAL) {
            board.send(&[COMMAND | CONFIG, SET_CLOCK, CLOCK_PAL, 0, 0, 0])?;
            if board.query(GET_CLOCK)?.first() != Some(&CLOCK_PAL) {
                return Err(Error::Clock);
            }
        }
        let n = board.query(READ_NUMSIDS)?.first().copied().unwrap_or(0).min(4) as usize;
        let sockets = board.query(READ_SOCKETCFG)?;
        board.sids = sids_of(&sockets, n);
        Ok(board)
    }

    fn line(&mut self, up: bool) -> Result<(), Error> {
        let setup = ControlOut {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: 0x22,
            value: up as u16,
            index: INTERFACE as u16,
            data: &[],
        };
        self.iface.control_out(setup, TIMEOUT).wait().map_err(lost)
    }

    // One packet on its own, waited for: only while no stream is in flight.
    fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.out.transfer_blocking(Buffer::from(bytes), TIMEOUT).status.map_err(lost)
    }

    fn query(&mut self, what: u8) -> Result<Vec<u8>, Error> {
        self.send(&[COMMAND | CONFIG, what, 0, 0, 0, 0])?;
        let c = self.inp.transfer_blocking(Buffer::new(64), TIMEOUT);
        c.status.map_err(lost)?;
        Ok(c.buffer.into_vec())
    }

    /// Every SID's registers to 0 and its reset line pulsed: what a chip is after power-up.
    pub fn reset(&mut self) -> Result<(), Error> {
        self.send(&[COMMAND | RESET_SID, 0])
    }

    /// The registers of the SID at `base` set to 0 at once, outside any stream.
    pub fn clear(&mut self, base: u8) -> Result<(), Error> {
        for r in 0..0x19u8 {
            self.send(&[WRITE | 2, base + r, 0])?;
        }
        Ok(())
    }

    /// Queue a packet behind those in flight.
    pub fn submit(&mut self, bytes: &[u8]) {
        self.out.submit(Buffer::from(bytes));
    }

    /// The command a stream carries to reset the chips where it stands.
    pub fn reset_packet() -> [u8; 2] {
        [COMMAND | RESET_SID, 0]
    }

    pub fn pending(&self) -> usize {
        self.out.pending()
    }

    /// The oldest packet in flight once the board has taken it, or None if it has not by `timeout`.
    pub fn wait(&mut self, timeout: Duration) -> Option<Result<(), Error>> {
        if self.out.pending() == 0 {
            std::thread::sleep(timeout);
            return None;
        }
        self.out.wait_next_complete(timeout).map(|c| c.status.map_err(lost))
    }

    /// Stop: what is in flight dropped, the chips reset, the interface let go.
    pub fn close(mut self) {
        self.shut();
    }

    fn shut(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.out.cancel_all();
        while self.out.pending() > 0 {
            if self.out.wait_next_complete(TIMEOUT).is_none() {
                break;
            }
        }
        if self.started {
            let _ = self.reset();
        }
        let _ = self.line(false);
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.shut();
    }
}

// The SIDs `READ_SOCKETCFG` describes, in register order. Its twelve bytes: $37 $7F, then for each
// socket (enabled << 4 | dual), its kind of chip, (first SID's type << 4 | second's); then each
// socket's (first SID's id | second's << 4), a byte of flags, and $FF. A SID's id is its place in
// register order; $F is a SID turned off.
fn sids_of(cfg: &[u8], n: usize) -> Vec<Chip> {
    let mut sids = vec![Chip::Unknown; n];
    if cfg.len() < 12 || cfg[0] != READ_SOCKETCFG || cfg[1] != 0x7f {
        return sids;
    }
    for s in 0..2 {
        let (on, dual) = (cfg[2 + s * 3] >> 4 != 0, cfg[2 + s * 3] & 0x0f != 0);
        let types = cfg[4 + s * 3];
        let ids = cfg[8 + s];
        let places = [(ids & 0x0f, types >> 4), (ids >> 4, types & 0x0f)];
        for &(id, t) in &places[..if dual { 2 } else { 1 }] {
            if on && (id as usize) < n {
                sids[id as usize] = Chip::from_type(t);
            }
        }
    }
    sids
}

/// A packet for the board and the stretch of its time line it plays: from `from`, where the write
/// before its first was made, to `to`, where its last is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub bytes: Vec<u8>,
    pub from: u64,
    pub to: u64,
}

/// Writes on the board's time line, cut into timed-write packets. No packet plays longer than `span`
/// cycles, so the packets the board holds stand for a known stretch of time however sparse the writes
/// are; and fillers carry the time where no write does, a fifteenth of `span` apart, so a packet is as
/// full there as where the song writes -- the board holds as many packets of either, which is what
/// the completions' count of them (`AHEAD`) takes. A register is the board's: $00-$1F its first SID,
/// $20-$3F its second, and so on, so the writes of every chip a song plays share one time line.
pub struct Packer {
    span: u64,
    last: Option<u64>,
    cur: Vec<u8>,
    cur_from: u64,
    pub ready: VecDeque<Packet>,
}

impl Packer {
    pub fn new(span: u64) -> Self {
        assert!((1..=MAX_GAP).contains(&span));
        Packer { span, last: None, cur: Vec::with_capacity(64), cur_from: 0, ready: VecDeque::new() }
    }

    /// Start the time line at `at`, with no write there: the first write then waits its own gap after
    /// the packet arrives, which gives the next packets that long to arrive behind it -- a board that
    /// has just woken can be a millisecond or two slow to take the second.
    pub fn begin(&mut self, at: u64) {
        assert!(self.last.is_none(), "a time line begins once");
        self.last = Some(at);
    }

    /// Where the last write stands on the time line.
    pub fn last(&self) -> Option<u64> {
        self.last
    }

    /// A write meant for cycle `at`, made there or as soon after as the writes before it allow: one
    /// a cycle at most. A write made late takes the time back from the gaps after it.
    pub fn write(&mut self, at: u64, reg: u8, val: u8) {
        let at = self.last.map_or(at, |l| at.max(l + 1));
        self.advance(at);
        self.emit(at, reg, val);
    }

    /// Fill the time line up to `to` with fillers, `span` apart, so a board short of writes still
    /// has the time in hand.
    pub fn advance(&mut self, to: u64) {
        let fill = (self.span / WRITES_PER_PACKET as u64).max(1);
        while let Some(l) = self.last.filter(|&l| to > l + fill) {
            self.emit(l + fill, FILLER, 0);
        }
    }

    /// The packet being filled, closed, so it goes out now.
    pub fn flush(&mut self) {
        if !self.cur.is_empty() {
            let to = self.last.unwrap_or(self.cur_from);
            self.ready.push_back(Packet { bytes: std::mem::take(&mut self.cur), from: self.cur_from, to });
            self.cur.reserve(64);
        }
    }

    fn emit(&mut self, at: u64, reg: u8, val: u8) {
        let prev = self.last.unwrap_or(at);
        let n = self.cur.len().saturating_sub(1) / 4;
        if !self.cur.is_empty() && (n == WRITES_PER_PACKET || at - self.cur_from > self.span) {
            self.flush();
        }
        if self.cur.is_empty() {
            self.cur.push(TIMED);
            self.cur_from = prev;
        }
        let gap = (at - prev).saturating_sub(1) as u16;
        self.cur.extend_from_slice(&[reg & 0x7f, val, (gap >> 8) as u8, gap as u8]);
        self.cur[0] = TIMED | (self.cur.len() - 1) as u8;
        self.last = Some(at);
    }
}

/// Where the board stands on the time line, from when its packets complete.
///
/// A completion is a bound: when packet k completes the board has taken packet k - AHEAD at least,
/// so it stood at that packet's `from` or past it. Each completion bounds when the board
/// stood at cycle 0 from above; the least bound of the last `window` is the estimate. While the
/// board is kept full that is exact to within a packet, and a completion read late only gives a
/// looser bound, which the least ignores.
pub struct Tracker {
    clock: f64,
    window: Duration,
    epoch: Instant,
    sent: VecDeque<u64>,
    done: VecDeque<u64>,
    bounds: VecDeque<(Instant, f64)>,
    start: Option<f64>,
    end: u64,
}

impl Tracker {
    /// `clock` the board's cycles a second.
    pub fn new(clock: f64, window: Duration, epoch: Instant) -> Self {
        Tracker {
            clock,
            window,
            epoch,
            sent: VecDeque::new(),
            done: VecDeque::with_capacity(AHEAD + 2),
            bounds: VecDeque::new(),
            start: None,
            end: 0,
        }
    }

    /// A packet went out at `now`. The first starts playing as it arrives.
    pub fn sent(&mut self, p: &Packet, now: Instant) {
        if self.start.is_none() {
            self.start = Some(self.secs(now) - p.from as f64 / self.clock);
        }
        self.sent.push_back(p.from);
        self.end = self.end.max(p.to);
    }

    /// The oldest packet out completed at `now`.
    pub fn completed(&mut self, now: Instant) {
        let Some(from) = self.sent.pop_front() else { return };
        self.done.push_back(from);
        if self.done.len() > AHEAD + 1 {
            self.done.pop_front();
        }
        if self.done.len() == AHEAD + 1 {
            let bound = self.secs(now) - self.done[0] as f64 / self.clock;
            while self.bounds.back().is_some_and(|b| b.1 >= bound) {
                self.bounds.pop_back();
            }
            self.bounds.push_back((now, bound));
        }
        while self.bounds.front().is_some_and(|b| now.duration_since(b.0) > self.window) && self.bounds.len() > 1 {
            self.bounds.pop_front();
        }
    }

    /// When the board stood at cycle 0, in seconds from the epoch: the least bound, or where the
    /// first packet arrived while there is none.
    pub fn zero(&self) -> Option<f64> {
        self.bounds.front().map(|b| b.1).or(self.start)
    }

    /// The board's place on the time line at `now`: never past the last write it has.
    pub fn position(&self, now: Instant) -> f64 {
        self.zero().map_or(0.0, |z| ((self.secs(now) - z) * self.clock).clamp(0.0, self.end as f64))
    }

    /// The last cycle a packet out plays to.
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Packets out and not yet taken.
    pub fn in_flight(&self) -> usize {
        self.sent.len()
    }

    fn secs(&self, t: Instant) -> f64 {
        t.duration_since(self.epoch).as_secs_f64()
    }
}

