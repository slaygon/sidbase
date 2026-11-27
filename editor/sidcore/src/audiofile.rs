//! Mono 16-bit audio files, written as the samples are made: a WAV, and a FLAC that flacenc encodes
//! a block at a time. Each goes back to its header at the end for what only the end knows -- the
//! WAV its sizes, the FLAC its sample count and MD5.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::config;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Context, Fill, FrameBuf};

/// The file types an export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Wav,
    Flac,
}

/// A file on its way: created, given its samples as they are made, finished.
pub enum Writer {
    Wav(Wav),
    Flac(Box<Flac>),
}

impl Writer {
    pub fn create(path: &Path, format: Format, rate: u32) -> Result<Writer, String> {
        match format {
            Format::Wav => Wav::create(path, rate).map(Writer::Wav),
            Format::Flac => Flac::create(path, rate).map(|f| Writer::Flac(Box::new(f))),
        }
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        match self {
            Writer::Wav(w) => w.push(samples),
            Writer::Flac(f) => f.push(samples),
        }
    }

    /// Cue points for `finish` to write, (sample, label), in a WAV: a FLAC has none.
    pub fn cue(&mut self, cues: &[(u64, String)]) {
        if let Writer::Wav(w) = self {
            w.cues = cues.to_vec();
        }
    }

    pub fn finish(self) -> Result<(), String> {
        match self {
            Writer::Wav(w) => w.finish(),
            Writer::Flac(f) => f.finish(),
        }
    }
}

/// 16-bit mono PCM in a RIFF WAVE file.
pub struct Wav {
    out: BufWriter<File>,
    bytes: u64,
    /// (sample, label), written after the samples as a cue point each
    pub cues: Vec<(u64, String)>,
}

// The most sample bytes a RIFF file's 32-bit sizes can count.
const WAV_MOST: u64 = u32::MAX as u64 - 36;

impl Wav {
    pub fn create(path: &Path, rate: u32) -> Result<Wav, String> {
        let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
        out.write_all(&wav_header(rate, 0)).map_err(|e| e.to_string())?;
        Ok(Wav { out, bytes: 0, cues: Vec::new() })
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        self.bytes += 2 * samples.len() as u64;
        if self.bytes > WAV_MOST {
            return Err("longer than a WAV file can hold".into());
        }
        for s in samples {
            self.out.write_all(&s.to_le_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), String> {
        let data = self.bytes as u32;
        let cues = cue_chunks(&self.cues);
        let riff = u32::try_from(36 + self.bytes + cues.len() as u64).map_err(|_| "longer than a WAV file can hold".to_string())?;
        self.out.write_all(&cues).map_err(|e| e.to_string())?;
        let mut f = self.out.into_inner().map_err(|e| e.error().to_string())?;
        // the RIFF chunk's size, which counts all but its own 8 bytes, then the data chunk's
        f.seek(SeekFrom::Start(4))
            .and_then(|_| f.write_all(&riff.to_le_bytes()))
            .and_then(|_| f.seek(SeekFrom::Start(40)))
            .and_then(|_| f.write_all(&data.to_le_bytes()))
            .map_err(|e| e.to_string())
    }
}

// A cue point for each of `cues`, (sample, label), and its label, in the chunks wave editors read
// them from: "cue ", and a "labl" each in the "adtl" list.
fn cue_chunks(cues: &[(u64, String)]) -> Vec<u8> {
    if cues.is_empty() {
        return Vec::new();
    }
    let n = cues.len() as u32;
    let mut b = Vec::new();
    b.extend_from_slice(b"cue ");
    b.extend_from_slice(&(4 + 24 * n).to_le_bytes());
    b.extend_from_slice(&n.to_le_bytes());
    for (id, (at, _)) in (1u32..).zip(cues) {
        let at = *at as u32;
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&at.to_le_bytes()); // its place in the order played
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0; 8]); // the chunk's start and the block's, 0 in a file of one data chunk
        b.extend_from_slice(&at.to_le_bytes());
    }
    let mut list = b"adtl".to_vec();
    for (id, (_, name)) in (1u32..).zip(cues) {
        let text: Vec<u8> = name.bytes().filter(|&c| c != 0).collect();
        let size = 4 + text.len() as u32 + 1;
        list.extend_from_slice(b"labl");
        list.extend_from_slice(&size.to_le_bytes());
        list.extend_from_slice(&id.to_le_bytes());
        list.extend_from_slice(&text);
        list.push(0);
        if size % 2 == 1 {
            list.push(0);
        }
    }
    b.extend_from_slice(b"LIST");
    b.extend_from_slice(&(list.len() as u32).to_le_bytes());
    b.extend(list);
    b
}

fn wav_header(rate: u32, data: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// 16-bit mono samples in a FLAC file, a block at a time.
pub struct Flac {
    out: BufWriter<File>,
    // The stream with no frames in it: its header, written again at the end with what the frames
    // came to. Always 42 bytes, whatever it says.
    head: Stream,
    buf: FrameBuf,
    ctx: Context,
    cfg: Verified<config::Encoder>,
    pend: Vec<i32>,
}

const FLAC_BLOCK: usize = 4096;

impl Flac {
    pub fn create(path: &Path, rate: u32) -> Result<Flac, String> {
        let mut head = Stream::new(rate as usize, 1, 16).map_err(|e| e.to_string())?;
        head.stream_info_mut().set_block_sizes(FLAC_BLOCK, FLAC_BLOCK).map_err(|e| e.to_string())?;
        let cfg = config::Encoder::default().into_verified().map_err(|(_, e)| e.to_string())?;
        let buf = FrameBuf::with_size(1, FLAC_BLOCK).map_err(|e| e.to_string())?;
        let mut out = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
        out.write_all(&bytes_of(&head)?).map_err(|e| e.to_string())?;
        Ok(Flac { out, head, buf, ctx: Context::new(16, 1), cfg, pend: Vec::with_capacity(FLAC_BLOCK) })
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        for &s in samples {
            self.pend.push(s as i32);
            if self.pend.len() == FLAC_BLOCK {
                self.frame()?;
            }
        }
        Ok(())
    }

    // The samples pending as one frame, the way flacenc's own encoder makes each.
    fn frame(&mut self) -> Result<(), String> {
        self.buf.fill_interleaved(&self.pend).map_err(|e| e.to_string())?;
        self.ctx.fill_interleaved(&self.pend).map_err(|e| e.to_string())?;
        let n = self.ctx.current_frame_number().unwrap_or(0);
        let frame = flacenc::encode_fixed_size_frame(&self.cfg, &self.buf, n, self.head.stream_info())
            .map_err(|e| e.to_string())?;
        self.head.stream_info_mut().update_frame_info(&frame);
        self.out.write_all(&bytes_of(&frame)?).map_err(|e| e.to_string())?;
        self.pend.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), String> {
        if !self.pend.is_empty() {
            self.frame()?;
        }
        let info = self.head.stream_info_mut();
        // every frame's block size but the last's, which is how the format states a fixed one
        info.set_block_sizes(FLAC_BLOCK, FLAC_BLOCK).map_err(|e| e.to_string())?;
        info.set_total_samples(self.ctx.total_samples());
        info.set_md5_digest(&self.ctx.md5_digest());
        let head = bytes_of(&self.head)?;
        let mut f = self.out.into_inner().map_err(|e| e.error().to_string())?;
        f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(&head)).map_err(|e| e.to_string())
    }
}

// A FLAC component's bytes: every one written here ends on a byte.
fn bytes_of(c: &impl BitRepr) -> Result<Vec<u8>, String> {
    let mut sink = ByteSink::new();
    c.write(&mut sink).map_err(|e| e.to_string())?;
    Ok(sink.into_inner())
}

