# SIDbase

An editor for the Commodore 64's SID chip. The front is a DAW's: a timeline with clips, a
piano roll, automation lanes and a transport. The back is a real 6502 player and a cycle-exact
chip emulation, so *why* a note sounds as it does is made visual, drawn from tracing the chip's
behaviour.

## The song, two ways

Two views over one set of bytes - not an import, not a conversion. The **DAW view** is clips
and a piano roll; the **Tracker view** is the song as a tracker shows it: order list, note columns, hex. An
edit in either shows in the other, which makes the Tracker view a live legend for what a DAW gesture compiles
to. **Editor mode** on the toolbar - two notes for Tracker, the clips under a playhead for
DAW - switches between them and keeps the position.

Hex, nibbles and the rest of a C64's number rules are on the [8-bit basics](eightbit.md) page, and taken
for granted everywhere else.

## Where things are

- **Toolbar** -- rewind to start, the clip's start, stop, play, the clip's end, record,
  the Loop and the metronome, snap, follow and the anchor, the three views (scopes, signal
  path, frames), fill the window, the view switch, the octave / instrument entry defaults, and
  merge.
- **Timeline** -- the ruler, one track per voice, their automation lanes, the scope column.
- **Tab strip** -- Clip editor, Instrument, Live clips, Clip list, Song settings, Capacity,
  Export, Import, always under the timeline.
- **Middle panel** -- the picked tab, one at a time; clicking the open tab closes the panel.
  The button at the strip's right end puts two tabs side by side, each with its own strip.
- **File / Edit / View / Help menus** -- open and save, snap, chip reset, settings, automation
  lanes, the pages, this help window. `Export...` writes the `.sid`, the audio and a MIDI file.
- **Status bar** -- why an edit did something other than you asked, or nothing. Click it for
  the whole story on the [Error messages](errors.md) page.

## Getting a sound out

1. **Double-click a clip** in the timeline to open it in the clip editor; double-click empty
   grid there to draw a note.
2. The **Instrument** tab opens the instrument editor. Pick a slot, then build its envelope and its
   [lanes](instrument.md#the-lanes) - waveform, pulse, filter, pitch, vibrato.
3. **Space** plays, **F1** plays from the top, **F3** plays a clip round and round. Notes typed
   in Tracker sound as you enter them. **Preferences > Keys** changes any key.
4. **Save** writes the editable project, a `.sidbase`; **File > Export...** packs a
   ready-to-play PSID, or writes the song's audio as WAV or FLAC, or its notes as a MIDI file.

## Coming from a modern DAW

The terms map almost one to one, with these catches:

| In your DAW | In SIDbase | The catch |
|---|---|---|
| Tracks | Voices V1, V2, V3 | Exactly three. Polyphony is arranged, not added. |
| Clips / regions | Clips on a voice track | Repeats of one pattern are one object; hovering one lights every linked copy. |
| Piano roll | Clip editor | Notes sit on integer steps; a step's length is the song tempo, in frames. |
| A synth plugin | Instrument | Not a synth patch: a small program of per-frame table steps that drives the chip. |
| Automation lanes | Automation lanes | Four: one global, one per voice, each accepting a fixed set of parameters. |
| Mixer / gain | Master volume only | The SID has one global volume register; per-voice level is the envelope's job. |

## Coming from a SID tracker

SIDbase's player descends from **CensorEd 1.7**, but a GoatTracker, SID Factory II or SID-Wizard
musician will know most of what a song is made of here:

| In a SID tracker | In SIDbase |
|---|---|
| Patterns, and an order list for each voice | Clips on each voice's track; the [Tracker view](retro.md) shows them as an order list |
| Wave, pulse and filter tables | An instrument's [lanes](instrument.md#the-lanes), each with its own start, loop and speed, from a pool the instruments share |
| Hard restart, the gate timer | Built in, per instrument: two frames, or the instrument's Gate lead |

The keyboard does as much of the work as in a tracker: notes are played in from the computer
keyboard, the Tracker view takes hex as it is typed, and every key can be changed under
**Preferences > Keys**.

Songs from all three [import](import.md) as songs to go on working on. A GoatTracker or SID
Factory II song keeps its tracker's own rules in Song settings, so it plays as it did there.

## What is under the preview

Most editors for a retro target hold a second, host-side reimplementation of the player, and
the two can drift. SIDbase has none: the preview **is** the player. The editor assembles the 6502
player that ships in your exported `.sid`, runs it in a cycle-exact 6502 emulation, and
clocks reSIDfp between its register writes at their true cycles. An edit rebuilds the whole
song image in a millisecond or two, and the audio callback swaps it in mid-playback.

So the preview refuses what the export refuses: nothing sounds fine here and breaks on the way
out.

## The rest of this help

- [DAW view](daw.md) -- tracks, clips, linked-copy highlighting, automation lanes, scopes.
- [Clip editor](clips.md) -- the piano roll: drawing, selecting, moving, resizing, the command lane.
- [Instrument](instrument.md) -- the instrument list, envelope and hard restart, the lanes, curves.
- [Signal path](signal.md) -- what the chip did, traced; the ADSR delay, TEST, clicks.
- [Tracker view](retro.md) -- order list, voice columns, the table view, note entry.
- [Follow modes](follow.md) -- the four of them, and which to reach for.
- [Toolbar](toolbar.md) -- every button on the top row, and the File / Edit / View / Help menus.
- [Commands](commands.md) -- every opcode, its parameters, and where each may be entered.
- [Keyboard](keyboard.md) -- the keys of every view.
- [Glossary](glossary.md) -- the abbreviations and terms, LFSR to zero page.

The help window opens on the page for the panel in front of you and turns with it; with
**Follow context** off, under the search field, it stays on the page you are reading. **F12**
or **Help > Help** opens it.
