// File > Export: what leaves SIDbase as a file of another kind -- the packed .sid, with the manifest
// describing player addresses, the song's audio as WAV or FLAC, the mix and stems of it, or its
// notes as a MIDI file. A window over the editor, as the file window is: what to write and where,
// then the export, the audio rendered on a thread of its own while the window shows how far it has got.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use eframe::egui;
use egui::Rect;
use sidcore::audiofile::Format;
use sidcore::render::{self, Output, Spec};
use sidcore::song::{AudioExport, MidiExport, Song};

use super::browser;

/// What became of the window this pass.
pub enum Event {
    /// Closed with nothing written.
    Closed,
    /// These files written; the window closes.
    Wrote(Vec<PathBuf>),
    /// Nothing written, for the reason given, by the kind of file it was to be; the window stays.
    Failed { why: String, kind: usize },
}

/// The kinds of file the window writes, as `ExportWin::kind` counts them.
pub const SID: usize = 0;
pub const AUDIO: usize = 1;
pub const MIDI: usize = 2;

// One file of the audio: what it plays, and what its name ends with.
struct Part {
    out: Output,
    suffix: String,
}

// The BPMs the Pace's slider and box offer, where the song's own range is wider.
const BPM_FIELD: std::ops::RangeInclusive<f64> = 20.0..=400.0;

// What an audio export plays: the song, its ticks from the start to the end, and the loop point the
// passes go back to. Between locators is the start point to the end point, once; else the loop's
// start to its end where the song exports its loop, else the top to the last clip. The points come
// before Last clip wins, which would start the song over at its last clip: an end point past it is
// played to in silence, as the loop plays there.
fn span(song: &Song, a: &AudioExport) -> (Song, u32, u32, Option<u32>) {
    let (start, end, back) = if a.between_locators && song.loop_a < song.loop_b {
        (song.loop_a, song.loop_b, None)
    } else {
        match song.export_range() {
            Some((s, r, b)) => (s, b, Some(r)),
            None => (0, song.clips_end(), None),
        }
    };
    (render::run_on(song, end), start, end, back)
}

// The BPM the stretch `a` exports plays at, and the slowest and the fastest it paces to
// (`render::pace_range`); None where it does not pack.
fn pace_of(a: &AudioExport) -> Option<(f64, f64, f64)> {
    sidcore::with_song(|s| {
        let (song, start, end, _) = span(s, a);
        render::pace_range(&song, start, end, BPM_FIELD).ok()
    })
    .flatten()
}

struct Job {
    progress: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<(), String>>,
    paths: Vec<PathBuf>,
}

pub struct ExportWin {
    // SID, AUDIO or MIDI
    kind: usize,
    name: String,
    dir: PathBuf,
    // the audio's settings as the window holds them, the song's whenever no gesture is under way
    audio: AudioExport,
    choose: Option<browser::Browser>,
    recent: Vec<PathBuf>,
    song_dir: Option<PathBuf>,
    look: browser::Look,
    // files there already, waiting for a yes
    replace: Option<Vec<PathBuf>>,
    job: Option<Job>,
    said: Option<String>,
    // something set in the window: until then the song keeps the settings it had, whatever the
    // window opened on
    touched: bool,
    // it opened on what is heard, a mute or a solo being on
    heard: bool,
    // the BPM the song plays at, and the slowest and the fastest it paces to (`render::pace_range`);
    // None where it does not pack
    pace: Option<(f64, f64, f64)>,
    // the Between locators `pace` was found for
    paced_for: bool,
    // the MIDI file's settings, as `audio` is the audio's, and whether one has been set here
    midi: MidiExport,
    midi_touched: bool,
    // the BPM the song plays at for most of what the MIDI file holds, at the song's own beat; None
    // until the MIDI rows first ask, or where the song does not play
    midi_bpm: Option<Option<f64>>,
}

impl ExportWin {
    /// The window on the kind of file last exported, to `name` in `dir`. With `heard` -- the voices
    /// and the instruments heard, where a mute or a solo is on -- the audio holds what is heard: the
    /// voices heard, the instruments heard, and not the mix, which holds what is not.
    pub fn open(kind: usize, name: String, dir: PathBuf, recent: &[PathBuf], song_dir: Option<PathBuf>, look: browser::Look,
                heard: Option<(u8, u64, u64)>) -> ExportWin {
        let mut audio = sidcore::export_settings().map(|e| e.audio).unwrap_or_default();
        if let Some((voices, instruments, every)) = heard {
            audio.mix = false;
            audio.voices = if voices == 7 { 0 } else { voices };
            audio.instruments = if instruments == every { 0 } else { instruments };
        }
        let (pace, paced_for) = (pace_of(&audio), audio.between_locators);
        let midi = sidcore::export_settings().map(|e| e.midi).unwrap_or_default();
        ExportWin { kind, name, dir, audio, choose: None, recent: recent.to_vec(), song_dir, look, replace: None, job: None, said: None,
                    touched: false, heard: heard.is_some(), pace, paced_for, midi, midi_touched: false, midi_bpm: None }
    }

    /// The kind of file it was left on, for the next window to open on.
    pub fn kind(&self) -> usize {
        self.kind
    }

    /// The file window's sort and size, as Choose... left them.
    pub fn look(&self) -> browser::Look {
        self.look
    }

    /// One pass of the window, with the keys the editor held back for it, and the .sid's own
    /// fields drawn by the caller. Some when something became of it.
    pub fn show(&mut self, ctx: &egui::Context, keys: Vec<egui::Event>, psid: &mut dyn FnMut(&mut egui::Ui)) -> Option<Event> {
        let pal = super::pal();
        // Choose... has the keys while it is open
        let (mine, theirs) = if self.choose.is_some() { (Vec::new(), keys) } else { (keys, Vec::new()) };
        ctx.input_mut(|i| i.events.extend(mine));
        let mut event = self.poll(ctx);
        let names = sidcore::with_song(|s| s.names.clone()).unwrap_or_default();
        let song = sidcore::export_settings();
        // Esc takes back the question, else stops a render, else closes the window
        if self.choose.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.replace.take().is_none() {
            match &self.job {
                Some(j) => j.stop.store(true, Ordering::Relaxed),
                None => return Some(Event::Closed),
            }
        }
        // the song takes a gesture's settings once it is over: one step in its history a gesture, and
        // none for what the window opened on
        if self.touched && song.as_ref().is_some_and(|e| e.audio != self.audio) && !ctx.input(|i| i.pointer.any_down()) {
            let a = self.audio.clone();
            sidcore::set_export(move |e| e.audio = a);
        }
        if self.midi_touched && song.as_ref().is_some_and(|e| e.midi != self.midi) && !ctx.input(|i| i.pointer.any_down()) {
            let m = self.midi.clone();
            sidcore::set_export(move |e| e.midi = m);
        }
        let ext = match self.kind {
            SID => "sid",
            MIDI => "mid",
            _ if self.audio.flac => "flac",
            _ => "wav",
        };
        let parts = parts(&self.audio, &names);
        let base = clean(&self.name);
        let files: Vec<String> = if base.is_empty() {
            Vec::new()
        } else if self.kind == MIDI {
            vec![format!("{base}.mid")]
        } else if self.kind == SID {
            let mut f = vec![format!("{base}.sid")];
            if song.as_ref().is_some_and(|e| e.manifest) {
                f.push(format!("{base}.sid.json"));
            }
            f
        } else {
            parts.iter().map(|p| format!("{base}{}.{ext}", p.suffix)).collect()
        };
        let busy = self.job.is_some();
        let pad = egui_daw::ts(16.0);
        let w = egui_daw::ts(640.0).min(ctx.content_rect().width() - 2.0 * pad - 48.0).max(egui_daw::ts(360.0));
        let dim = |t: &str| egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(11.0));
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(egui_daw::ts(6.0));
            ui.label(egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(10.0)));
        };
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(pad.min(100.0) as i8));
        let mut go = false;
        egui::Modal::new(egui::Id::unique("export")).frame(frame).show(ctx, |ui| {
            ui.set_width(w);
            ui.label(egui::RichText::new("Export the song").size(egui_daw::ts(14.0)));
            ui.add_space(egui_daw::ts(8.0));
            ui.add_enabled_ui(!busy, |ui| {
                let mut k = self.kind;
                let r = egui_daw::Segmented::new(&mut k, &[".sid", "Audio", "MIDI"]).show(ui, pal);
                shot("kind", r.rect);
                if k != self.kind {
                    (self.kind, self.replace, self.said) = (k, None, None);
                }
            });
            ui.add_space(egui_daw::ts(6.0));
            // what the window lays out between the kind and the file, in the room a small editor
            // window leaves it
            let room = (ctx.content_rect().height() - 2.0 * pad - 64.0 - egui_daw::ts(200.0)).max(egui_daw::ts(120.0));
            egui::ScrollArea::vertical().id_salt("export_body").max_height(room).auto_shrink([false, true]).show(ui, |ui| ui.add_enabled_ui(!busy, |ui| {
                if self.kind == MIDI {
                    let was = self.midi.clone();
                    self.midi_rows(ui, pal);
                    self.midi_touched |= self.midi != was;
                } else if self.kind == SID {
                    psid(ui);
                    head(ui, "MANIFEST");
                    let on = song.as_ref().is_some_and(|e| e.manifest);
                    let (now, r) = super::switch_row(ui, pal, on, "Write a manifest with it", "");
                    shot("manifest", r);
                    if now != on {
                        sidcore::set_export(move |e| e.manifest = now);
                    }
                    ui.label(dim("A .json named as the .sid, for a demo or a game: where to call the player, where to set the \
                                  volume, and where to read what each voice plays -- its instrument, note, gate and step, \
                                  and the last MARK."));
                } else {
                    let was = self.audio.clone();
                    self.audio_rows(ui, pal, &names);
                    self.touched |= self.audio != was;
                }
            }));
            ui.add_space(egui_daw::ts(10.0));
            // what it writes, and where
            if let Some(j) = &self.job {
                let f = j.progress.load(Ordering::Relaxed) as f32 / 1000.0;
                let r = ui.add(egui::ProgressBar::new(f).show_percentage().desired_width(w));
                shot("progress", r.rect);
            } else if let Some(t) = self.replace.clone() {
                ui.horizontal(|ui| {
                    let n = t.len();
                    let what = if n == 1 {
                        format!("{} is there already. Replace it?", t[0].file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
                    } else {
                        format!("{n} of the files are there already. Replace them?")
                    };
                    ui.label(egui::RichText::new(what).color(pal.warn));
                    let yes = ui.button("Replace");
                    shot("Replace", yes.rect);
                    if yes.clicked() {
                        go = true;
                    }
                    let no = ui.button(if n == 1 { "Keep it" } else { "Keep them" });
                    shot("Keep", no.rect);
                    if no.clicked() {
                        self.replace = None;
                    }
                });
            } else if let Some(s) = &self.said {
                ui.label(egui::RichText::new(s).color(pal.warn).size(egui_daw::ts(11.0)));
            } else {
                let shown = match files.len() {
                    0 if base.is_empty() => "Nothing to write: the file needs a name.".to_string(),
                    0 => "Nothing to write: choose what the audio holds.".to_string(),
                    1 => format!("Writes {}", files[0]),
                    n => format!("Writes {n} files: {}", files.join(", ")),
                };
                ui.add(egui::Label::new(dim(&shown)).wrap());
            }
            ui.add_space(egui_daw::ts(6.0));
            ui.horizontal(|ui| {
                ui.label("Save as");
                let r = ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.name).desired_width(egui_daw::ts(200.0)).margin(egui_daw::FIELD_MARGIN));
                shot("name", r.rect);
                if r.changed() {
                    self.replace = None;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
                ui.label(dim(&format!(".{ext}  in")));
                let folder = self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.dir.to_string_lossy().into_owned());
                ui.label(egui::RichText::new(folder).size(egui_daw::ts(12.0))).on_hover_text(self.dir.to_string_lossy());
                let c = ui.add_enabled(!busy, egui::Button::new("Choose..."));
                shot("Choose...", c.rect);
                if c.clicked() {
                    let spec = browser::Spec {
                        title: "Export to",
                        verb: "Choose",
                        filters: match self.kind {
                            SID => &[("Packed PSID", &["sid"])],
                            MIDI => &[("MIDI", &["mid"])],
                            _ if self.audio.flac => &[("FLAC", &["flac"])],
                            _ => &[("WAV", &["wav"])],
                        },
                        dir: Some(self.dir.clone()),
                        name: Some(format!("{base}.{ext}")),
                        save: true,
                        instruments: false,
                    };
                    self.choose = Some(browser::Browser::open(spec, &self.recent, self.song_dir.clone(), self.look));
                }
            });
            ui.add_space(egui_daw::ts(8.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if busy { "Stop" } else { "Export" };
                let ready = busy || !files.is_empty();
                let r = ui.add_enabled(ready, egui::Button::new(label));
                shot("Export", r.rect);
                if r.clicked() {
                    match &self.job {
                        Some(j) => j.stop.store(true, Ordering::Relaxed),
                        None => {
                            self.replace = None;
                            go = true;
                        }
                    }
                }
                let cancel = ui.add_enabled(!busy, egui::Button::new("Cancel"));
                shot("Cancel", cancel.rect);
                if cancel.clicked() {
                    event = Some(Event::Closed);
                }
            });
        });
        if go && event.is_none() {
            event = self.export(&files, &parts);
        }
        if let Some(b) = self.choose.as_mut() {
            let answer = b.show(ctx, theirs);
            self.look = b.look();
            match answer {
                Some(browser::Answer::Pick(p)) => {
                    self.choose = None;
                    if let Some(d) = p.parent() {
                        self.dir = d.to_path_buf();
                    }
                    if let Some(s) = p.file_stem() {
                        self.name = s.to_string_lossy().into_owned();
                    }
                    self.replace = None;
                }
                Some(_) => self.choose = None,
                None => {}
            }
        }
        event
    }

    // The audio's rows: what it holds, then the file, the length, the pace and the image.
    fn audio_rows(&mut self, ui: &mut egui::Ui, pal: &egui_daw::Palette, names: &[String]) {
        if self.paced_for != self.audio.between_locators {
            (self.pace, self.paced_for) = (pace_of(&self.audio), self.audio.between_locators);
        }
        let a = &mut self.audio;
        // the instruments the drum view marks Percussive
        let drums = sidcore::with_song(|s| (0..names.len().min(64)).filter(|&i| s.instr_drum[i][0] != 0).fold(0u64, |m, i| m | 1 << i))
            .unwrap_or(0);
        let dim = |t: &str| egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(11.0));
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(egui_daw::ts(6.0));
            ui.label(egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(10.0)));
        };
        let grid = |ui: &mut egui::Ui, id: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Grid::new(id).num_columns(2).spacing([egui_daw::ts(12.0), egui_daw::ts(6.0)]).show(ui, |ui| add(ui));
        };
        head(ui, "WHAT IT HOLDS");
        if self.heard {
            ui.label(dim("Lit as you hear the song now, with a mute or a solo on."));
        }
        grid(ui, "export_what", &mut |ui| {
            ui.label("The mix");
            let (on, r) = super::switch_row(ui, pal, a.mix, "every voice and instrument", "");
            shot("mix", r);
            a.mix = on;
            ui.end_row();
            ui.label("Voices");
            ui.horizontal(|ui| {
                for v in 0..3u8 {
                    let r = super::lit_toggle(ui, pal, &format!("V{}", v + 1), a.voices & 1 << v != 0, false);
                    shot(&format!("V{}", v + 1), r.rect);
                    if r.clicked() {
                        a.voices ^= 1 << v;
                    }
                }
                ui.label(dim("a file each"));
            });
            ui.end_row();
            ui.label("Instruments");
            ui.horizontal(|ui| {
                let mut each = a.each as usize;
                let r = egui_daw::Segmented::new(&mut each, &["Together", "A file each"]).show(ui, pal);
                shot("each", r.rect);
                a.each = each == 1;
                if ui.small_button("None").clicked() {
                    a.instruments = 0;
                }
                let r = ui.add_enabled(drums != 0, egui::Button::new("Percussive").small().selected(drums != 0 && a.instruments == drums))
                    .on_hover_text("Light the instruments marked Percussive, and only them")
                    .on_disabled_hover_text("No instrument of the song is marked Percussive: the drum view's switch marks one");
                shot("percussive", r.rect);
                if r.clicked() {
                    a.instruments = drums;
                }
            });
            ui.end_row();
        });
        egui::ScrollArea::vertical().id_salt("export_instruments").max_height(egui_daw::ts(96.0)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, n) in names.iter().enumerate().take(64) {
                    let label = format!("{i:02X} {}", if n.is_empty() { "(unnamed)" } else { n });
                    let r = super::lit_toggle(ui, pal, &label, a.instruments & 1 << i != 0, false);
                    shot(&format!("instrument {i:02X}"), r.rect);
                    if r.clicked() {
                        a.instruments ^= 1 << i;
                    }
                }
            });
        });
        ui.label(dim("A stem plays the voices or instruments it is of and mutes the rest as the solo does, ring \
                      modulation and sync on the voices muted still steering what plays."));
        head(ui, "THE FILE");
        grid(ui, "export_file", &mut |ui| {
            ui.label("Format");
            let mut f = a.flac as usize;
            let r = egui_daw::Segmented::new(&mut f, &["WAV", "FLAC"]).show(ui, pal)
                .on_hover_text("A WAV holds the song's markers as cue points; a FLAC holds none.");
            shot("format", r.rect);
            a.flac = f == 1;
            ui.end_row();
            ui.label("Sample rate");
            let rates = [44_100u32, 48_000, 96_000];
            let mut k = rates.iter().position(|&r| r == a.rate).unwrap_or(0);
            let r = egui_daw::Segmented::new(&mut k, &["44100", "48000", "96000"]).show(ui, pal);
            shot("rate", r.rect);
            a.rate = rates[k];
            ui.end_row();
            ui.label("Chip noise");
            let (on, r) = super::switch_row(ui, pal, !a.minus_chip, "kept in the mix and the stems",
                "Off: exported with the chip's noise subtracted, sample by sample - a cleaner mix, stems adding up \
                 closer to it.");
            shot("chip noise", r);
            a.minus_chip = !on;
            ui.end_row();
            ui.label("Noise file");
            let (on, r) = super::switch_row(ui, pal, a.noise_file, "the chip's noise as a file of its own",
                "The chip's noise alone, as a file. Mixed back into a file exported without it, it gives the chip's \
                 sound.");
            shot("noise file", r);
            a.noise_file = on;
            ui.end_row();
        });
        head(ui, "HOW LONG, AND AT WHAT PACE");
        // (whether the song exports its loop, whether the locators stand apart)
        let (looped, apart) = sidcore::with_song(|s| (s.export_range().is_some(), s.loop_a < s.loop_b)).unwrap_or((false, false));
        let between = a.between_locators && apart;
        let pace = self.pace;
        grid(ui, "export_length", &mut |ui| {
            ui.label("Length");
            ui.horizontal(|ui| {
                if looped {
                    // as tall without the passes' field, so the rows under it stay where they are
                    ui.set_min_height(ui.spacing().interact_size.y);
                }
                if between {
                    ui.label(dim("between the locators, once"));
                } else if looped {
                    ui.label("the locator start point to the locator end point, then")
                        .on_hover_text("The locators are on: double-click their band on the ruler to switch them off and export the whole song.");
                    let r = ui.add(egui::DragValue::new(&mut a.passes).range(0..=99).suffix(" more laps"))
                        .on_hover_text("A lap plays from the locator loop point to the locator end point.");
                    shot("passes", r.rect);
                } else {
                    ui.label(dim("the song, to its last clip"));
                }
            });
            ui.end_row();
            ui.label("Between locators");
            ui.add_enabled_ui(apart, |ui| {
                let what = if apart { "from the locator start point to the locator end point, once" } else { "the locator points stand together: set them apart on the ruler" };
                let (on, r) = super::switch_row(ui, pal, between, what,
                    "Only from the locator start point to the locator end point, once, the locators on or off.");
                shot("between locators", r);
                if on != between {
                    a.between_locators = on;
                    // the pace is found for it on the next pass
                    ui.ctx().request_repaint();
                }
            });
            ui.end_row();
            ui.label("Tail");
            let r = ui.add(egui::DragValue::new(&mut a.tail).range(0.0..=30.0).speed(0.1).fixed_decimals(1).suffix(" s"));
            shot("tail", r.rect);
            ui.end_row();
            ui.label("Fade out");
            let r = ui.add(egui::DragValue::new(&mut a.fade).range(0.0..=30.0).speed(0.1).fixed_decimals(1).suffix(" s"));
            shot("fade", r.rect);
            ui.end_row();
            ui.label("Pace");
            let mut k = a.bpm.is_some() as usize;
            let song_bpm = pace.map_or("the song's BPM".to_string(), |p| format!("the song's {:.1} BPM", p.0));
            let r = egui_daw::Segmented::new(&mut k, &[song_bpm.as_str(), "exactly"]).show(ui, pal);
            shot("pace", r.rect);
            ui.end_row();
            if k == 0 {
                a.bpm = None;
            } else if let Some((own, lo, hi)) = pace {
                ui.label("BPM");
                ui.horizontal(|ui| {
                    // a copy inside the range the song paces in, written back only when moved: a BPM
                    // saved outside it is left as it is until one is set here, and exports at the
                    // range's end (`export`); the slider sets it to the tenth
                    let mut b = a.bpm.map_or(own.round(), |b| b as f64).clamp(lo, hi);
                    ui.spacing_mut().slider_width = egui_daw::ts(200.0);
                    let s = ui.add(egui::Slider::new(&mut b, lo..=hi).show_value(false).trailing_fill(true));
                    if s.changed() {
                        b = ((b * 10.0).round() / 10.0).clamp(lo, hi);
                    }
                    shot("bpm slider", s.rect);
                    let v = ui.add(egui::DragValue::new(&mut b).range(lo..=hi).speed(0.1).max_decimals(3).suffix(" BPM")
                        .update_while_editing(false));
                    shot("bpm", v.rect);
                    if s.changed() || v.changed() || a.bpm.is_none() {
                        a.bpm = Some(b as f32);
                    }
                    ui.label(dim(&format!("{lo:.1} to {hi:.1}"))).on_hover_text(
                        "The BPMs this song can be exported at, the instruments keeping close to their speed.");
                });
                ui.end_row();
            }
            ui.label("Plays");
            let mut k = a.export_image as usize;
            let r = egui_daw::Segmented::new(&mut k, &["the preview's image", "the .sid's"]).show(ui, pal);
            shot("image", r.rect);
            a.export_image = k == 1;
            ui.end_row();
        });
    }

    // The job's end, when it has come: written, stopped, or failed.
    fn poll(&mut self, ctx: &egui::Context) -> Option<Event> {
        let j = self.job.as_ref()?;
        match j.done.try_recv() {
            Ok(r) => {
                let j = self.job.take().expect("the job");
                match r {
                    Ok(()) => Some(Event::Wrote(j.paths)),
                    Err(e) if e == render::CANCELLED => {
                        self.said = Some("Stopped, and nothing written.".into());
                        None
                    }
                    Err(e) => Some(Event::Failed { why: e, kind: AUDIO }),
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                Some(Event::Failed { why: "the render stopped without a word".into(), kind: AUDIO })
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
                None
            }
        }
    }

    // Export: asked first where a file is there already, then the .sid or the MIDI file written, or
    // the audio's render started.
    fn export(&mut self, files: &[String], parts: &[Part]) -> Option<Event> {
        let name = clean(&self.name);
        if name.is_empty() || files.is_empty() {
            return None;
        }
        let paths: Vec<PathBuf> = files.iter().map(|f| self.dir.join(f)).collect();
        let there: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
        if !there.is_empty() && self.replace.as_ref() != Some(&there) {
            self.replace = Some(there);
            return None;
        }
        self.replace = None;
        self.said = None;
        if self.kind == SID {
            let manifest = paths.len() > 1;
            let wrote = sidcore::with_song(|s| sidcore::pack3::export::write_sid(s, &paths[0], &name, manifest));
            return match wrote.unwrap_or_else(|| Err("no song is open".into())) {
                Ok(()) => Some(Event::Wrote(paths)),
                Err(e) => Some(Event::Failed { why: format!("{}: {e}", paths[0].display()), kind: SID }),
            };
        }
        if self.kind == MIDI {
            // the song as it stands, played for its tempo and slides outside the song's lock
            let made = sidcore::with_song(|s| s.clone()).ok_or_else(|| "no song is open".to_string()).and_then(|s| {
                let (start, end) = sidcore::midifile::span(&s);
                sidcore::midifile::export(&s, start, end, &name, &self.midi)
            });
            return match made.and_then(|bytes| std::fs::write(&paths[0], bytes).map_err(|e| e.to_string())) {
                Ok(()) => Some(Event::Wrote(paths)),
                Err(e) => Some(Event::Failed { why: format!("{}: {e}", paths[0].display()), kind: MIDI }),
            };
        }
        let a = self.audio.clone();
        let Some((song, start, end, back)) = sidcore::with_song(|s| span(s, &a)) else { return None };
        // the song paced here rather than on the render's thread, so a BPM it cannot be paced to is
        // said in the window: the range is drawn from its ends, which leaves a gap inside it possible
        let (song, pace) = match (a.bpm, self.pace) {
            (Some(b), Some((_, lo, hi))) => match render::pace(&song, start, end, (b as f64).clamp(lo, hi)) {
                Ok((paced, pace)) => (paced, Some(pace)),
                Err(e) => {
                    self.said = Some(format!("Not exported: {e}. A BPM nearer the song's own exports."));
                    return None;
                }
            },
            _ => (song, None),
        };
        let spec = Spec {
            rate: a.rate,
            model: song.params.sid_model,
            pace,
            start,
            end,
            repeat: back.filter(|_| a.passes > 0).map(|r| (r, a.passes)),
            tail: a.tail as f64,
            fade: a.fade as f64,
            outputs: parts.iter().map(|p| p.out).collect(),
            // a WAV's cue points: the markers, by name or by number
            cues: song.markers.iter().zip(1..).map(|(m, n)| (m.tick, super::marker_label(n, &m.name))).collect(),
        };
        let spec = if a.export_image { render::for_export(&song, spec) } else { spec };
        let format = if a.flac { Format::Flac } else { Format::Wav };
        let (tx, rx) = mpsc::channel();
        let (progress, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (p, s, to) = (progress.clone(), stop.clone(), paths.clone());
        std::thread::spawn(move || {
            let made = if a.export_image { sidcore::edpack3::Preview::for_export(&song) } else { sidcore::preview_for(&song) };
            let r = made.and_then(|mut m| render::render_to_files(&mut m, &spec, &to, format, &mut |f| {
                p.store((f.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
                !s.load(Ordering::Relaxed)
            }));
            let _ = tx.send(r);
        });
        self.job = Some(Job { progress, stop, done: rx, paths });
        None
    }
}

impl ExportWin {
    // The MIDI file's rows: what it holds, the beat it counts the song in, how it writes an
    // arpeggio, and how long it is.
    fn midi_rows(&mut self, ui: &mut egui::Ui, pal: &egui_daw::Palette) {
        let dim = |t: &str| egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(11.0));
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(egui_daw::ts(6.0));
            ui.label(egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(10.0)));
        };
        let grid = |ui: &mut egui::Ui, id: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Grid::new(id).num_columns(2).spacing([egui_daw::ts(12.0), egui_daw::ts(6.0)]).show(ui, |ui| add(ui));
        };
        head(ui, "WHAT IT HOLDS");
        ui.add(egui::Label::new(dim("The song's notes for a DAW: a track for each instrument they play, named as the instrument \
                                     and set to a piano for you to give it a sound there. The notes keep their lengths, and the \
                                     bend lines, portamentos and glides go in as pitch bends. A track that bends further than 2 \
                                     semitones sets its bend range to fit, up to 48. The tempo is the song's own, so the file \
                                     keeps time with the song's audio. What makes an instrument's sound - its programs and its \
                                     vibrato - stays here.")).wrap());

        // The beat: the song's own unless one is set here, for the file alone.
        let Some((sig0, beat0)) = sidcore::params().map(|p| (p.time_sig, p.beat_ticks)) else { return };
        if self.midi_bpm.is_none() {
            self.midi_bpm = Some(sidcore::with_song(|s| {
                let (a, b) = sidcore::midifile::span(s);
                render::song_bpm(s, a, b).ok()
            }).flatten());
        }
        let m = &mut self.midi;
        head(ui, "THE BEAT");
        grid(ui, "export_beat", &mut |ui| {
            ui.label("Time signature");
            let sig = m.time_sig.unwrap_or(sig0);
            let was = super::TIME_SIGS.iter().position(|s| *s == sig).unwrap_or(usize::MAX);
            let mut k = was;
            let r = egui_daw::Segmented::new(&mut k, &super::TIME_SIG_NAMES).show(ui, pal);
            shot("time signature", r.rect);
            if k != was {
                m.time_sig = Some(super::TIME_SIGS[k]).filter(|&s| s != sig0);
            }
            ui.end_row();
            ui.label("Ticks a beat");
            let mut beat = m.beat_ticks.unwrap_or(beat0);
            let r = ui.add(egui::DragValue::new(&mut beat).range(1..=64).clamp_existing_to_range(false));
            shot("ticks a beat", r.rect);
            if r.changed() {
                m.beat_ticks = Some(beat).filter(|&b| b != beat0);
            }
            ui.end_row();
        });
        let (sig, beat) = (m.time_sig.unwrap_or(sig0), m.beat_ticks.unwrap_or(beat0));
        ui.horizontal_wrapped(|ui| {
            // a quarter note is a beat's ticks times the beat's note over four
            let quarter = |s: [u8; 2], b: u8| b.max(1) as f64 * s[1].max(1) as f64 / 4.0;
            if let Some(Some(bpm)) = self.midi_bpm {
                ui.label(dim(&format!("A DAW reads this file at {:.2} BPM.", bpm * quarter(sig0, beat0) / quarter(sig, beat))));
            }
            if m.time_sig.is_some() || m.beat_ticks.is_some() {
                let r = ui.small_button("As the song").on_hover_text(format!(
                    "The song's own beat, as Settings has it: {}/{}, {beat0} ticks a beat", sig0[0], sig0[1]));
                shot("as the song", r.rect);
                if r.clicked() {
                    (m.time_sig, m.beat_ticks) = (None, None);
                }
            }
        });
        ui.label(dim("The beat the file counts the song in, for the file alone: a song whose own beat does not fit its \
                      music shows an odd BPM in a DAW until it is counted as it is played. Settings keeps the song's."));

        head(ui, "ARPEGGIOS");
        grid(ui, "export_arps", &mut |ui| {
            ui.label("Arpeggios");
            let mut k = m.arps.min(2) as usize;
            let r = egui_daw::Segmented::new(&mut k, &["As written", "Note by note", "As chords"]).show(ui, pal);
            shot("arpeggios", r.rect);
            m.arps = k as u8;
            ui.end_row();
        });
        ui.add(egui::Label::new(dim(match m.arps {
            sidcore::midifile::ARPS_STEPS => "Each step of an arpeggio is a note of its own, as fast as the player steps it - up to 50 \
                                              a second - on into the release: as loud as the note while the gate is up, then as the \
                                              envelope falls.",
            sidcore::midifile::ARPS_CHORDS => "The notes an arpeggio steps through, together as a chord for as long as its note \
                                               sounds.",
            _ => "Each note as it is written, its arpeggio left in its sound.",
        })).wrap());
        ui.add(egui::Label::new(dim("An arpeggio is what an instrument's Arp lane loops on, or the one an ARP plays, and the steps \
                                     its Pitch lane loops on. A fixed note, and the steps before the loop, shape the sound and \
                                     are left out.")).wrap());

        head(ui, "HOW LONG");
        let looped = sidcore::with_song(|s| s.export_range().is_some()).unwrap_or(false);
        ui.label(dim(if looped { "From the locator start point to the locator end point, once." } else { "The song, to its last clip." }));
    }
}

// The files the audio settings make, in the order they are written: the mix, the voices, the
// instruments, and the chip's own noise where it is asked for as a file of its own. A mix alone is
// the song's own name.
fn parts(a: &AudioExport, names: &[String]) -> Vec<Part> {
    let mut v = Vec::new();
    if a.mix {
        v.push(Part { out: Output { voices: 7, instruments: None, minus_chip: a.minus_chip }, suffix: " - Mix".into() });
    }
    for k in 0..3u8 {
        if a.voices & 1 << k != 0 {
            v.push(Part { out: Output { voices: 1 << k, instruments: None, minus_chip: a.minus_chip }, suffix: format!(" - Voice {}", k + 1) });
        }
    }
    let named = |i: usize| format!(" - {i:02X} {}", clean(names.get(i).map_or("", String::as_str)));
    let chosen: Vec<usize> = (0..names.len().min(64)).filter(|&i| a.instruments & 1 << i != 0).collect();
    if a.each {
        for &i in &chosen {
            v.push(Part { out: Output { voices: 7, instruments: Some(1 << i), minus_chip: a.minus_chip }, suffix: named(i) });
        }
    } else if !chosen.is_empty() {
        let suffix = if chosen.len() == 1 { named(chosen[0]) } else { " - Instruments".into() };
        let set = chosen.iter().fold(0u64, |s, &i| s | 1 << i);
        v.push(Part { out: Output { voices: 7, instruments: Some(set), minus_chip: a.minus_chip }, suffix });
    }
    if a.noise_file {
        v.push(Part { out: Output { voices: 0, instruments: None, minus_chip: false }, suffix: " - Chip noise".into() });
    }
    if v.len() == 1 && a.mix {
        v[0].suffix.clear();
    }
    v
}

// A name as a file can carry it on every system: no separator, nothing Windows refuses.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect::<String>().trim().trim_end_matches('.').to_string()
}

fn shot(_: &str, _: Rect) {}

