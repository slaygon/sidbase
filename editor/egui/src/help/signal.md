# The signal path

A strip at the foot of the instrument editor showing what the SID did to the selected instrument's voice, cycle by cycle, on one time axis. **View > Signal Path** opens it in a window of its own from any page.

## How it is drawn

The editor keeps the last 60 seconds of the player's SID writes with their true cycle stamps, and a replay chip - a reSIDfp instance - walks that history forward, recording each voice's state 128 times a frame. The rows are that recording, traced from the chip rather than drawn from the settings:

- An envelope at 14 is the envelope generator's counter at 14, not a curve drawn from the ADSR nibbles.

- The oscillator row draws the waveform from reSIDfp's **own tables** at the real accumulator value, combined waveforms included: pulse *and* triangle is not a pulse but a table of its own, different on a 6581 and an 8580. Noise is the shift register's output, not a function of the accumulator, so it is drawn as a stand-in texture.

## Two sources: song and still

The **song** / **still** pair at the strip's right picks what it draws.

**song** is the live capture of what the chip does as the song plays: the note in its context - the filter another voice left behind, the instrument the voice played before this one. The view for when something in the arrangement sounds wrong.

**still** plays the open instrument once, on a chosen note, with nothing else in the song, and draws the hard-restart window before the note, every register write of the run and the release tail after the gate falls, zoomed to that span. Nothing has to be playing for **still**, and nothing is: the same player plays the note in the same emulation, off to one side, and the view is its recording. The view for designing a sound.

- **It re-runs when you change the instrument** - a knob, a curve, an ADSR nibble.

- **It waits for you to finish, and shows when it is behind.** Nothing re-runs while a knob is held or a key is down. While the view is older than the controls - during the gesture, and while the run computes - a thin red line runs clockwise round the edge of the **still** button. A long sound takes the better part of a second.

- **It works on an instrument no note plays yet.** The run places the note itself.

- **It plays on your play-along voice.** That is voice 1 unless you have armed another, and the filter treats the run as it treats the notes you play: on a voice the song does not send through the filter, it plays unfiltered. The header shows the voice: `instr $01 still v2`.

- **It shows the hard restart, and the keyboard cannot.** A key enters the player at the note-init, with no hard-restart window: the sequencer sets that window up in the frames *before* a note it knows is coming. The still run goes through the sequencer, so those frames are there.

### The still controls

**hold** is how long the note is held before the gate falls, in **clip steps**: the clip editor's steps, at the song's tempo. On **auto** the run holds the note until the instrument's programs have all come round to somewhere they have already been *and* the envelope has reached its sustain level, then releases. An instrument that cuts its own gate short - most percussion - ends there instead.

Click **hold** for that number, to drag up for a longer note or down for a shorter one; click again for **auto**. With **shift** held, a drag of **hold** or **note** moves an eighth as far as the pointer, for single steps, and keeps its place when shift comes up.

**note** is the pitch the run plays, and it matters: a filtered bass can sit under the cutoff at one pitch and over it at the next, and a vibrato of one depth in cents is a different frequency step at each.

**It follows the keyboard.** A note played on the keys, over MIDI or typed into the Tracker view becomes the run's note. A drag overrides it until the next note you play; a click goes back to the last one.

**fit** puts the window back around the whole run.

**Editing keeps your place.** A new run is drawn in the window you were looking at; the view re-fits only when you open a *different* instrument.

## The rows

### writes

Every store to `$d400`-`$d418` in the window, a tick at its true cycle, coloured by what it touches: control (gate and waveform) red, frequency blue, pulse width light blue, ADSR green, filter and volume dim, another voice's writes darker still.

The player writes the register file in one burst, so a frame's 25 or so stores land within a few hundred cycles, a wall of one-pixel ticks no pointer can pick apart. Bring the pointer near a cluster and it **fans out**: evenly spaced cells in a strip above the row, each with a leader line back to its tick. Hover a cell for that write.

**Zoomed out, the row changes meaning:** past roughly six pixels per frame it shows **per-frame counts**. Bar height is the frame's number of writes, and a bar goes full red when the voice's control byte *changed* that frame - a gate or a waveform switch - not when it was written: the player flushes the whole register file every frame, so a write marks nothing.

### gate

A held band, bright at its edges, labelled `on` and `off` at the transitions.

### envelope

The envelope generator's own counter, 0 to 255, with the stage: `A`, `D`, `S`, `R`.

**SID quirk:**

The stage is read off the chip's **ADSR state machine**, not the curve's slope. The SID has three states - attack, decay-sustain, release: in decay-sustain the counter falls to the sustain level and holds, so `S` means "in decay-sustain, and arrived". Read off the slope, a single decay would show as `D S D S D S`, the counter stepping down one at a time with flat gaps between.

### oscillator

The selected waveform's shape, drawn from the real 24-bit accumulator.

Where a pixel spans more than half a waveform period, the row draws the **min/max band** the wave sweeps instead of an alias of it: zoomed out, a note is a solid grey block, and zoomed in it resolves into its shape.

### out

The amplitude modulator - waveform times envelope, before any filter routing - banded the same way. It answers "is this voice making a sound", which on this chip is not "is its oscillator running".

On **still** with the strip attached, it makes way for the two filter rows below; **filtered** is the sound itself. Detached, the strip has it back.

### filter

**still** only. The filter's settings across the run: the green line is the cutoff, 0 at the row's foot to 2047 at its top, and each change of mode or resonance is labelled where it happens - `lp res 15`, or `v2 not routed` when the voice is not sent through the filter. The row is tinted where your voice *is* routed into it; where it is not, the cutoff line is dim - the filter may move, but does nothing to this sound. That is usually why a filter sweep does nothing.

Hover for the whole state: cutoff, resonance, mode, routed voices, volume.

**SID quirk:**

A voice routed into the filter with **no mode selected** is silent, not unfiltered: with no low-pass, band-pass or high-pass on, the filter gives nothing back.

### filtered

**still** only. What comes out of the chip: the voice after the filter, as you hear it - the row to watch while turning the cutoff or the resonance.

It is recorded at audio rate rather than rebuilt per pixel, so zoomed right in on a high note it looks coarser than the oscillator; zoomed out it uses the same band. Its scale is fixed: a filter that makes the sound quieter makes the row smaller.

There is no filter row on **song**: there the chip's output is all three voices mixed, and the filter cannot be taken apart per voice.

### scrub bar

The whole capture, the visible window marked. Red pips mark output steps large and isolated enough to be worth a look - see [N steps in mix](signal.md#n-steps-in-mix---and-what-it-cant-tell-you), below. A **still** run has none: they come from the mix of all three voices, and a still run is one voice alone.

## Controls

| Action | Effect |
|---|---|
| Drag in the rows | Pan. |
| Wheel | Pan sideways, at one pace at any zoom. |
| `Ctrl`+wheel | Zoom, anchored on the cycle under the pointer. |
| **N fr** button | Zoom in powers of two, 1 to 512 frames across. |
| Hover near a cluster | It fans out above the row; move up into the strip to pick one write. |
| Scrub bar | Click to centre the window there. |
| **audition** | Hold to retrigger the instrument, like playing the key. (song) |
| **live** / **parked** | The newest frame, or the window held where it is. (song) |
| **song** / **still** | The live capture, or one run of the open instrument. |
| **detach** / **attach** | The strip in its own window, and back to the instrument editor, which opens if it is closed. |

**Parking discards on resume:**

While parked nothing new is recorded, so the window stays put however long the song plays on. Going back to **live** **discards** what was held and starts a fresh capture, so the panel blanks for a moment: the frames played while parked were never recorded, and the replay walks contiguous frames - stitched across the hole, the chip would be in a state the song never reached.

## The ADSR delay bug

`A` at the gate write, the envelope flat, then a shaded span of a frame or two labelled `delay N fr` before the curve moves. The label is not early: the chip entered the attack state on the gate write, and the **counter** is late.

The envelope's step rate is not a countdown but a 15-bit LFSR, shifted once a cycle and compared against a value from a 16-entry table; the envelope steps only when they *match*. If the rate changes to a value the LFSR has already passed in its current run, the counter cannot step until the LFSR has gone all the way round. That trip is the number on screen:

```
15-bit LFSR full cycle = 32767 clocks
PAL frame              = 19656 clocks    (312 rasters x 63 cycles)
32767 / 19656          = 1.67 frames  ->  "delay 1.7 fr"
```

In wall time 32767 / 985248 Hz = 33.3 ms, against a 19.95 ms frame: `delay 1.7 fr` is the counter waiting out a whole LFSR cycle, anything shorter a partial wait. **This is why a drum with an instant attack can still sound late**, and no ADSR nibble shows it.

The span runs from the state change to the cycle the counter first moves, that cycle marked in the playhead colour, where the curve jumps. A state change within it does not restart it: gate on, gate off again, and the counter still not moved is *one* stall.

### What is not drawn as a stall, and why

**Sustain.** In decay-sustain the counter stops because it has *arrived* at the sustain level. A span is marked only where the counter is *due* to move: climbing in attack, falling towards sustain in decay, falling to silence in release.

**Anything the trace can't resolve.** The counter waits a rate period before the first step of every stage - the hardware working normally, not the delay bug. The trace samples 128 times a frame, so it sees only gaps longer than:

```
19656 clocks per frame / 128 samples = 153.6 clocks

attack 0:   7.7 clocks per step
attack 1:  30.9
attack 2:  61.8
attack 3:  92.7      <- all faster than one sample
attack 4: 146.8
```

At those rates the counter steps *between* samples, so a one-sample gap is the sampling and not the chip, and a stall is drawn only once it outlasts two samples. Every real one stays - the 32767-clock lap is 213 samples wide - and no figure of a hundred-odd clocks is quoted: at that size there is no measurement, only the sampling interval.

128 samples a frame is plenty for phase, which advances linearly between register writes and is interpolated exactly; the envelope counter is a step function, and a step between samples is not in the recording.

## TEST: the oscillator held in reset

A red-tinted span in the oscillator and out rows, labelled `TEST`: the control byte's TEST bit (`$08`) is set, which holds the accumulator at zero and freezes the noise register.

A standard drum technique: set TEST so the noise register starts from a known value on every hit, then clear it the next frame, and every hit sounds the same. **If you have percussion that is inconsistent between hits, the absence of this is the first thing to check.**

## `N steps in mix` - and what it can't tell you

The scrub bar's red pips mark frames where the output took a step both large and **isolated**. Size alone means nothing - a sawtooth's reset is a near-full-scale step every period - but a click has nothing comparable in its frame, where a waveform's own edges come dozens to a frame.

- **It is taken from the mixed output of all three voices**, the only audio-rate signal there is, so a pip can mark another voice's step while the voice drawn shows nothing - hence "in mix".

- **It can't flag a sound that clicks on every note**: then nothing stands out. Read the envelope and oscillator rows instead.

## The oscillator that never stops

The oscillator row moves on through a rest: only the TEST bit stops a SID oscillator, and the gate drives only the envelope. And **its phase at the next gate decides whether that note starts on a step or at a zero crossing** - a click or a clean entry - which no other view shows.

## Worked example: diagnosing a click

1. **Park on the note.** Drag or wheel to it; parked, the capture stays put while you work.

2. **Zoom to 1-2 frames across**, so the oscillator row resolves into its shape.

3. **Look at the oscillator phase at the gate edge.** A pulse gated while high starts on a full-amplitude step.

4. **Check the envelope for a `delay` span.** A late envelope on top of a phase step is the usual pairing.

5. **Check the writes row for a control change at the same cycle** - and for whether a hard restart or a TEST preceded it.
