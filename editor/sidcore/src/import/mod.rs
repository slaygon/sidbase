//! Tracker imports, in process, so the editor can open a GoatTracker / SidFactory2 / SID-Wizard
//! file through File->Import with nothing else installed on the machine -- and a MIDI file's notes.
//!
//! One entry point, two callers: the editor's File->Import and the binary's `--import` flag.
//! A format is chosen by the file's own magic, not its extension -- a renamed file is still the
//! song it was, and every one of these formats identifies itself in its first bytes.
pub mod gt;
pub mod gtins;
pub mod midi;
pub mod sf2;
pub mod swm;

/// What the file says it is.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Format {
    /// GoatTracker `GTS3`/`GTS4`/`GTS5`
    Gt,
    /// SID Factory II, whose second word is $1337
    Sf2,
    /// SID-Wizard `SWM1`, four bytes past the PRG load address
    Swm,
    /// A Standard MIDI File, `MThd`
    Midi,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Gt => "GoatTracker",
            Format::Sf2 => "SID Factory II",
            Format::Swm => "SID-Wizard",
            Format::Midi => "MIDI",
        }
    }
}

/// The per-song facts a file cannot record and a composer has to supply. GoatTracker's speed
/// multiplier is the one that bites: only GTUltra's `$1f` block saves it, so a plain file plays
/// at 1x unless its author says otherwise -- which the editor's import page asks for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub subtune: usize,
    pub multiplier: Option<u32>,
}

/// Which importer a file belongs to, read from its own first bytes.
pub fn detect(raw: &[u8]) -> Option<Format> {
    if raw.len() >= 6 && &raw[2..6] == b"SWM1" {
        return Some(Format::Swm);
    }
    if raw.starts_with(b"MThd") {
        return Some(Format::Midi);
    }
    if raw.len() >= 4 && matches!(&raw[0..4], b"GTS3" | b"GTS4" | b"GTS5" | b"GTS2" | b"GTS!") {
        return Some(Format::Gt);
    }
    // SF2 is a PRG: the load address, then $1337 at that address.
    if raw.len() >= 4 && raw[2] == 0x37 && raw[3] == 0x13 {
        return Some(Format::Sf2);
    }
    None
}

/// Import any of the four, as a v3 editor SaveFile and what did not come across as it was -- a MIDI
/// file with its first three parts on the voices (`midi::import` takes the import page's settings).
pub fn import(raw: &[u8], o: &Options) -> Result<(serde_json::Value, Notes), String> {
    match detect(raw) {
        Some(Format::Gt) => gt::import(raw, o.subtune, o.multiplier),
        Some(Format::Sf2) => sf2::import(raw),
        Some(Format::Swm) => swm::import_subtune(raw, o.subtune),
        Some(Format::Midi) => midi::import(raw, &midi::Settings::default()),
        None => Err(NOT_IMPORTABLE.into()),
    }
}

/// What a program has frame by frame, and the frame it comes back to, as a lane: its steps, the one its loop
/// comes back to and its Speed byte. The first step is the note's first frame and lasts no longer
/// (`pack3::wave::lane_walk`). The others are all as long as the values allow, 16 frames at most, and the loop
/// is the shortest there is, from as early as the values repeat. One that never moves is one step.
pub(crate) fn folded<T: PartialEq + Copy>(frames: &[T], rep: usize) -> (Vec<T>, usize, u8) {
    fn gcd(a: usize, b: usize) -> usize {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let lap = &frames[rep..];
    let period = (1..lap.len()).find(|&p| lap.len() % p == 0 && (p..lap.len()).all(|i| lap[i] == lap[i - p])).unwrap_or(lap.len());
    let at = |f: usize| if f < rep { frames[f] } else { lap[(f - rep) % period] };
    let mut entry = rep.max(1);
    while entry > 1 && at(entry - 1) == at(entry - 1 + period) {
        entry -= 1;
    }
    if (entry, period) == (1, 1) && at(0) == at(1) {
        return (vec![at(0)], 0, 0);
    }
    // A step begins where a value does and where the loop goes round. A loop of one value lasts as long as it is let.
    let end = entry + period;
    let begins = (2..end).filter(|&f| f == entry || at(f) != at(f - 1)).chain((period > 1).then_some(end));
    let apart = begins.map(|f| f - 1).fold(0, gcd).max(1);
    let long = (1..=16).rev().find(|n| apart % n == 0).unwrap_or(1);
    let data = std::iter::once(at(0)).chain((1..end).step_by(long).map(at)).collect();
    (data, 1 + (entry - 1) / long, ((long - 1) << 4) as u8)
}

/// What an import could not carry as it was, kind by kind in the order first met: the import
/// page shows them and the song's record keeps them. Only what changes the music is here -- a
/// command carried by another mechanism that plays the same is not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    /// dropped
    pub lost: Vec<Note>,
    /// carried, but not as it plays in its own tracker
    pub changed: Vec<Note>,
}

impl Notes {
    /// `n` more of a kind; 0 records a fact about the whole song, said once and uncounted
    pub fn lost(&mut self, what: &str, n: u32) {
        bump(&mut self.lost, what, n);
    }
    pub fn changed(&mut self, what: &str, n: u32) {
        bump(&mut self.changed, what, n);
    }
}

fn bump(v: &mut Vec<Note>, what: &str, n: u32) {
    match v.iter_mut().find(|x| x.what == what) {
        Some(x) => x.count += n,
        None => v.push(Note { what: what.to_string(), count: n }),
    }
}

const NOT_IMPORTABLE: &str = "not a GoatTracker, SID Factory II, SID-Wizard or MIDI file \
                              (no GTS3/GTS4/GTS5, $1337, SWM1 or MThd magic)";

/// An import as the song keeps it: the file it came from, how and when, and what did not come
/// across -- so a composer studying their song later can tell whether that file has moved on
/// since. The editor's import page writes it into the song's `import` field.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    /// the file's path as it was picked
    pub file: String,
    /// `Format::name`
    pub format: String,
    /// 0-based
    #[serde(default)]
    pub subtune: usize,
    #[serde(default)]
    pub multispeed: u32,
    /// local time, "YYYY-MM-DD hh:mm:ss +hh:mm"
    pub imported: String,
    /// the song file's last change as it stood at the import, in the same form; absent where the
    /// file system could not say. Also read under its older name, `module_changed`.
    #[serde(default, alias = "module_changed", skip_serializing_if = "Option::is_none")]
    pub file_changed: Option<String>,
    /// what the import dropped, one entry a kind
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<Note>,
    /// what it carried another way
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<Note>,
}

/// One kind of thing an import could not carry as it was, and how many times the song has it --
/// 0 where it is a fact about the whole song rather than a thing it has a number of.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Note {
    pub what: String,
    pub count: u32,
}

impl Note {
    /// as the import page and `sidbase --import` print it
    pub fn line(&self) -> String {
        if self.count > 0 { format!("{} x {}", self.count, self.what) } else { self.what.clone() }
    }
}

/// What a file says about itself before it is imported, which the import page shows and which
/// pre-fills the settings the file cannot record. Read by the importer's own container parse, so a
/// file it would refuse is refused here, before the open song is touched.
#[derive(Clone, Debug, PartialEq)]
pub struct Peek {
    pub format: Format,
    pub title: String,
    pub author: String,
    /// 1 where the format holds one song
    pub subtunes: usize,
    /// what the file records, where its format saves one: GTUltra's `$1f` block, SID-Wizard's
    /// frame speed; None where it cannot say
    pub multispeed: Option<u32>,
    /// a MIDI file's parts, tempo and time signature
    pub midi: Option<midi::Summary>,
}

pub fn peek(raw: &[u8]) -> Result<Peek, String> {
    // a name field up to its first NUL: GoatTracker keeps whatever its buffer held after it, so
    // a title can arrive as "title\0\x7f"
    let text = |s: &str| s.split('\0').next().unwrap_or("").trim_end().to_string();
    match detect(raw) {
        Some(Format::Gt) => {
            let c = gt::parse(raw, 0, None)?;
            Ok(Peek { format: Format::Gt, title: text(&c.songname), author: text(&c.authorname), subtunes: c.nsub as usize,
                      multispeed: c.info.get("multiplier").copied().filter(|&m| m > 0), midi: None })
        }
        Some(Format::Sf2) => {
            sf2::parse(raw)?;
            Ok(Peek { format: Format::Sf2, title: String::new(), author: String::new(), subtunes: 1, multispeed: None, midi: None })
        }
        Some(Format::Swm) => {
            let c = swm::parse(raw)?;
            Ok(Peek { format: Format::Swm, title: String::new(), author: text(&c.author), subtunes: c.subtunes as usize,
                      multispeed: Some(c.framespd as u32), midi: None })
        }
        Some(Format::Midi) => {
            let m = midi::peek(raw)?;
            Ok(Peek { format: Format::Midi, title: String::new(), author: String::new(), subtunes: 1, multispeed: None, midi: Some(m) })
        }
        None => Err(NOT_IMPORTABLE.into()),
    }
}

