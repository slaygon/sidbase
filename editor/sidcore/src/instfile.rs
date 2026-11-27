//! The instrument file: `.sidins`, one instrument or a set, JSON written a line a field so it
//! reads and diffs like the song file. Loading takes a `.sidbase` song as well, whose whole
//! instrument list it offers, and a GoatTracker 2 `.ins` (`import::gtins`) -- told apart by what
//! the bytes are, not by the file's name.

use crate::song::{InstrData, SaveFile, Song};

// Written in every file and checked on reading, as the song file's version is: a file from a newer
// build is refused rather than half-read. Bump it with any change an older reader would get wrong.
// 2: `vibgen` holds the vibrato generator's new knobs; a version-1 file's are cleared on reading,
// as `Song::from_save` clears an older song's, and its curve kept.
const SIDINS_VERSION: u32 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
struct InstrFile {
    sidins: u32,
    instruments: Vec<InstrData>,
}

/// The `.sidins` text for `ds`: a line a field, and a line a program.
pub fn sidins_text(ds: &[InstrData]) -> String {
    fn j<T: serde::Serialize + ?Sized>(v: &T) -> String {
        serde_json::to_string(v).unwrap_or_else(|_| "null".into())
    }
    let mut s = format!("{{\n  \"sidins\": {SIDINS_VERSION},\n  \"instruments\": [\n");
    for (k, d) in ds.iter().enumerate() {
        s += &format!("    {{\n      \"name\": {},\n      \"record\": {},\n      \"glide\": {},\n      \"pw12\": {},\n",
                      j(&d.name), j(&d.record), d.glide, j(&d.pw12));
        s += &format!("      \"gt\": {},\n      \"fw\": {},\n      \"vibrato\": {},\n      \"vibgen\": {},\n      \"sweepgen\": {},\n",
                      d.gt, d.fw, j(&d.vibrato), j(&d.vibgen), j(&d.sweepgen));
        s += "      \"lanes\": [\n";
        for (n, l) in d.lanes.iter().enumerate() {
            s += &format!("        {}{}\n", j(l), if n + 1 < d.lanes.len() { "," } else { "" });
        }
        s += &format!("      ]\n    }}{}\n", if k + 1 < ds.len() { "," } else { "" });
    }
    s + "  ]\n}\n"
}

/// Every instrument a file holds: a `.sidins`, a `.sidbase` song's whole list, or a GoatTracker
/// instrument. Each comes back checked (`InstrData::refusal`), so a damaged file is refused here,
/// with its reason, rather than put into a song.
pub fn read_instruments(raw: &[u8]) -> Result<Vec<InstrData>, String> {
    if raw.starts_with(b"GTI") {
        return crate::import::gtins::read(raw).map(|d| vec![d]);
    }
    let not = || "neither an instrument file, a song nor a GoatTracker instrument".to_string();
    let text = std::str::from_utf8(raw).map_err(|_| not())?;
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| not())?;
    let ds = if v.get("sidins").is_some() {
        let f: InstrFile = serde_json::from_value(v).map_err(|e| format!("a damaged instrument file: {e}"))?;
        if f.sidins > SIDINS_VERSION {
            return Err(format!("an instrument file from a newer build (format {}; this one reads up to {SIDINS_VERSION})",
                               f.sidins));
        }
        let mut ds = f.instruments;
        if f.sidins < 2 {
            ds.iter_mut().for_each(|d| d.vibgen = [0; 5]);
        }
        ds
    } else if v.get("instruments").is_some() {
        let save: SaveFile = serde_json::from_value(v).map_err(|e| format!("a damaged song file: {e}"))?;
        save.check_version()?;
        let song = Song::from_save(save);
        (0..song.names.len()).filter_map(|i| song.instr_data(i)).collect()
    } else {
        return Err(not());
    };
    if ds.is_empty() {
        return Err("the file holds no instruments".into());
    }
    for (k, d) in ds.iter().enumerate() {
        if let Some(why) = d.refusal() {
            return Err(match (ds.len(), d.name.as_str()) {
                (1, _) => why,
                (_, "") => format!("instrument {} of the {}: {why}", k + 1, ds.len()),
                (_, name) => format!("{name}: {why}"),
            });
        }
    }
    Ok(ds)
}

