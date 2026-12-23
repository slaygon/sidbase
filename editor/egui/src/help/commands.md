# Command reference

A command runs when its step plays: an opcode and up to two parameters, in a lane *parallel* to the notes, so editing a note never touches its command and a command needs no note on its step.

A new command starts with the values you last gave one of its kind, until you close SIDbase.

## All 18 opcodes

| # | Code | Name | p1 | p2 | Effect |
|---|---|---|---|---|---|
| 0 | --- | None | - | - | No command. |
| 1 | TMP | Tempo | frames/tick | - | Song speed in frames per tick. Global and sticky. |
| 2 | VOL | Volume | volume | - | Master volume, 0-F. |
| 3 | FLT | Filter | res + routing | mode | Resonance and voice routing, and the passband mode - or **keep** to leave it alone. |
| 4 | MRK | Mark | event id | - | A value to the host-sync mailbox. No sound. |
| 5 | SWG | Swing | word lo | word hi | Groove: per-tick tempo deviation. |
| 6 | ADS | ADSR | AD | SR | Overrides this note's envelope, both halves. |
| 7 | CTO | Cutoff | cutoff | - | The filter cutoff, on the owning lane. |
| 8 | VBC | Vibrato curve | curve | row | Enters a vibrato curve at a row, in place of the instrument's vibrato. |
| 9 | AD. | Attack/Decay | AD | - | Attack/decay only, sustain/release left alone. |
| A | SR. | Sustain/Release | SR | - | Sustain/release only, attack/decay left alone. |
| B | FX. | Effect | kind | speed | A slide on the sounding note: 1 portamento up, 2 down, 3 toneporta, at the speed-table entry p2 points at; 0 returns to the instrument's own vibrato. |
| C | RPT | Re-point | program | lane | Points this voice's wave (1), pulse (2) or filter (3) program at another lane; lane 0 stops a pulse or filter program. |
| D | FRT | Filter route | mask | - | Which voices go through the filter, keeping the resonance and the running filter program. |
| E | VIB | Vibrato | rate | depth | The sounding note's Vibrato, without restarting it. |
| F | BND | Pitch bend | semitones | fine | A point of a bend line: the pitch at this step, from the note sounding. |
| 10 | ARP | Arpeggio | arpeggio | - | One of the song's arpeggios on the sounding note - under **Sticky ARP**, on every note of the voice until the next `ARP`. Empty: each instrument's own. |
| 11 | NST | Note start | switches | on | Whether the voice's notes start the pulse and the filter program over, and get a hard restart and a re-attack, until its next `NST`. |

The number is the one Tracker's type cell shows, in hex.

In Tracker a command is typed in hex, in the type cell and p1 / p2 ([Commands](keyboard.md#commands-command-columns) on the Keyboard page). `VIB` and the envelope and cutoff commands can also be drawn on a voice's automation track in the DAW.

## What each one does

### TMP Tempo

Frames per tick - lower is faster. It is **global and sticky**: it holds until the next `TMP`, whichever voice's lane it is on. **Stop** restores the song's default tempo, so an accidental `TMP 00` is no dead end.

A seek, a restart or a live edit replays the command lane from the start, so the tempo is right where it lands.

A tick must last at least 2 frames, so `TMP 01` plays only where every step of the song's **Swing** adds a frame or more.

### VOL Volume

The SID has one volume register for all three voices; per-voice dynamics are the envelope's (`ADS`, `AD.`, `SR.`).

### FLT Filter

p1 is the resonance and voice routing, p2 the passband mode - low-pass, band-pass, high-pass. Mode 8, **keep**, leaves the passband as the filter program last set it and changes only resonance and routing, as GoatTracker's `Bxy` does. Clearing the mode moves the chip's output a little even with no voice routed, so use **keep** on an `FLT` that only re-routes or stops the filter. A p1 of 0 stops the filter program.

Which voice drives the filter is no command but a song setting (Song settings -> Default filter voice), and nothing moves it mid-tune. The chip's one filter has one source for its cutoff: 1-3 are the voices, and **4 is the global automation lane** - set to 4, the global lane's `CTO` events own the filter outright, and no voice's own sweep can take it back.

The DAW view tags the driving voice **FLV** in its track header.

### MRK Mark

Writes an event id to the host-sync mailbox, with no sound, for a game or demo to poll and synchronise to.

### SWG Swing

The song's tempo is the *shortest* tick; swing adds 0-7 frames to each tick in a repeating cycle of up to four steps. A cycle length of 1 is no swing.

It is stored as a packed word, hence the two parameters; Song settings edits it as a length and its offsets.

A song can change its tempo with `TMP` or its swing with `SWG`, not both.

### ADS ADSR, AD. and SR.

`ADS` overrides the note's envelope, both halves at once: p1 attack/decay, p2 sustain/release.

`AD.` and `SR.` each write **one register and leave the other alone**, as GoatTracker's `5XY` and `6XY` do: the SID's two envelope registers are independent, and a mid-note change of the sustain level alone cannot be made with a command that writes both.

### CTO Cutoff

Sets the filter cutoff. It is the one opcode allowed on *both* the global lane and a voice lane, and not the same on each: from any lane it writes the cutoff, but only from the **global** lane does it arm the instrument's filter release. On a voice lane it moves the filter without transferring ownership.

### VIB Vibrato

Sets the sounding note's Vibrato and keeps it going rather than starting it again - a tie, for vibrato. It is the Vibrato an instrument has (Instrument -> VIBRATO): **p1** is the rate, one leg's length in frames (2-127; a whole period is two legs), with bit 7 set when the depth **follows the note**, and **p2** is the depth.

With the flag set the depth is a fraction of a semitone, as wide in every octave: 0 is none and 127 almost two semitones a frame. Without it the depth is a fixed amount, 0-255, added to the frequency each frame, wider in cents the lower the note.

It lasts until the note ends; the next note starts from its instrument again. `FX. 0` returns the sounding note to its instrument's own Vibrato, keeping its place in the wobble. GoatTracker's `4XY` and SidFactory2's `T1` import to `VIB`. While recording, the mod wheel's **vibrato stick** writes `VIB` with the toolbar's **Vib**, and `FX. 0` where the stick comes down (**mod**, under [The piano keys along the bottom](instrument.md#the-piano-keys-along-the-bottom)).

On a DAW automation track the marker reads as the period and the swing, e.g. `16f 50c`; a fixed depth is read at A-4 and marked `@A4`. The first one starts at a period of 16 frames and 50 cents, following the note.

In SidFactory2 songs the command starts the wobble afresh, a frame after its step, as SidFactory2 does; in every other song it goes on from where the wobble is.

### VBC Vibrato curve

p1 picks a vibrato curve and p2 the row it is entered at. The curve plays in place of the instrument's vibrato, as an instrument whose VIBRATO source is Curve plays one.

A `VBC` plays the curve from the pitch the voice has when it comes, each jump moving the pitch as far as the drawing jumps. Entered at its first row on a note's own step, the curve sounds as drawn, as it would from the instrument. Otherwise it plays shifted:

- from a later row, starting at the note's pitch rather than at the curve's value there;
- mid-note, by however far the vibrato before it had moved the pitch.

Pick both in the clip editor: click the `VBC` mark, then the box beside the lane, which draws the curve it enters with the dot it starts from lit. Its list draws every vibrato curve in the song as the instrument editor does, a dot where each row starts; a click on a dot enters that curve there. **Rows**, at the foot of the list, lists each curve's rows instead, as the instrument editor's row list does.

The first `VBC` starts on the song's first vibrato curve, at its first row. A song with none, such as a new song, is offered no `VBC` until an instrument has one ([C04](errors.md#c04-no-vibrato-curve)).

### BND Pitch bend

One point of a bend line: the pitch at this step, **p1** whole semitones from the sounding note (up or down) and **p2** the fraction of one, in 256ths. The clip editor draws the points as lines across the notes, and you shape them there; the export works each line out from the notes' own pitches, so no rate is stored.

### ARP Arpeggio

Plays one of the song's arpeggios: any an instrument's **Arp** lane or another `ARP` plays, or one named in the Arp lane's list, the song's chord library. Pick it in the clip editor: right-click the `ARP` mark, or click it and then the box beside the lane. The list has each instrument's own, then the named ones A to Z, then those with no name. While the song is stopped, pointing at one plays the step's note in its instrument with that arpeggio. **Keyboard**, at the foot of the list, lights each arpeggio's notes on a keyboard from the note the step plays (the dot), and **Guitar** beside it shows each as a guitar chord from that note, as on the instrument's **Arp** lane; click the lit one again for the offsets. The first `ARP` starts on the song's first arpeggio. A SID Factory II import's T3 arpeggios come in as `ARP`s, on the notes they play on.

- On a note's step, that note plays the arpeggio from its first step, as an instrument with it would.
- On a step where no note starts - an empty step or a tie - the sounding note changes to it there, its first step heard for a whole step from that tick.
- The next note plays its own instrument's arpeggio again - unless the song's **Sticky ARP** setting is on, when every later note of the voice plays the `ARP`'s, until the next `ARP`.
- An empty `ARP` is each instrument's own arpeggio: the sounding note's instrument's from that step, and under Sticky ARP the end of the voice's selection. An arpeggio of one step of 0 plays none.

It needs the song's **Arpeggio lane** setting on, as the Arp lane does; while it is off, an `ARP` is kept but not played. An arpeggio an `ARP` plays cannot be deleted from the Arp lane's list until the `ARP` is taken out.

### NST Note start

What the voice's notes do as they start, from the note on the same step until the voice's next `NST`. It has four switches:

- **Pulse** and **Cutoff** - each note **restarts** its instrument's pulse or filter program, as notes do without an `NST`, or the program already playing **runs on** under the notes, whichever instrument they have.
- **Hard restart** and **Re-attack** - **on** or **off** whatever the instrument has, or the **instrument's** own setting again.

A switch with nothing lit is left as it was, so an `NST` can change one and keep the others. Pick them in the clip editor: click the `NST` mark, then the box beside the lane. A click on the lit one takes that switch out of the command.

It needs no note on its step, and it holds from clip to clip and over the song's loop. On a step that has a command already, put it on the **Voice lane** row: it is not one of the two commands a step can play.

- A program has to be started before it can run on. With **Pulse** running on from the song's first note, no pulse program ever starts, and a pulse waveform is silent.
- A hard restart needs the re-attack, so **Re-attack** off means neither.
- With the song's **Hard restart** setting off, no note gets one.
- The keys you play yourself start the instrument as it is.

In Tracker, p1 is the switches the command sets and p2 the ones it turns on, added up: 1 pulse, 2 cutoff, 4 hard restart, 8 re-attack. One in p2 alone goes back to the instrument's own.

| From here on | p1 | p2 |
|---|---|---|
| The pulse runs on | 01 | 00 |
| The pulse restarts | 01 | 01 |
| The pulse and the cutoff run on | 03 | 00 |
| No hard restart | 04 | 00 |
| Hard restart as each instrument has it | 00 | 04 |

### FX. Effect, RPT Re-point, FRT Filter route

Three commands the importers write, so a GoatTracker or SidFactory2 song keeps what its patterns did:

- `FX.` starts a slide on the sounding note - portamento up (1) or down (2), or a toneporta to the note (3) - at the speed of the speed-table entry p2 points at. `FX. 0` ends it and returns the note to its instrument's own Vibrato.
- `RPT` points the voice's wave (1), pulse (2) or filter (3) program at another lane, from any step; lane 0 stops a pulse or filter program, and a wave program cannot stop. GoatTracker's `8XY`, `9XY` and `AXY`. Pick both in the clip editor: click the `RPT` mark, then the box beside the lane, which draws the program it points at. **Wave**, **Pulse** and **Filter** at the foot of its list show the song's programs of that kind as the instrument editor draws them - each waveform program with the pitch of the instrument that plays it, the pulse and cutoff curves, the filter tables - with **Stop** for pulse and filter. The program starts from its beginning.
- `FRT` changes which voices go through the filter, leaving the resonance and the running filter program alone: SidFactory2's filter mask.

## Where each can be entered

Which opcodes each place accepts follows from what the parameter *is*.

| Opcode | Pattern step | Global lane | Voice lane |
|---|---|---|---|
| TMP | yes | yes | no |
| VOL | yes | yes | no |
| FLT | yes | yes | no |
| MRK | yes | no | yes |
| SWG | yes | yes | no |
| ADS | yes | no | yes |
| CTO | yes | yes | yes |
| VBC | yes | no | no |
| AD. | yes | no | yes |
| SR. | yes | no | yes |
| FX. | yes | no | yes |
| RPT | yes | no | yes |
| FRT | yes | no | no |
| VIB | yes | no | yes |
| BND | yes | no | no |
| ARP | yes | no | yes |
| NST | yes | no | yes |

The **global lane** takes what is no one voice's business - tempo, volume, filter routing, filter ownership, swing, cutoff - and a **voice lane** what belongs to one voice - its envelope, its marks, its Vibrato, how its notes start.

`VBC` is refused on every automation lane: its row index means different things in the two playback walks, and nothing on that path translates between them.

**A limit worth knowing:**

A song's commands are deduplicated: it is distinct (opcode, p1, p2) combinations that count, so a hundred identical `TMP 06` rows cost one entry. An `NST` takes none. The first **64** cost nothing extra. Past 64 the export reaches up to **255** at a small cost in player time on that song, and past that it rounds cutoff values to a coarser step until they fit; a song that still does not fit is refused.

## The numbering, and older songs

A song file stores each command as its number, with the numbering it was saved in, so a song saved before the numbering changed opens renumbered, every command keeping its meaning; a command that no longer exists is removed as the song opens. The numbers last changed when five commands that never played left the set and the rest closed up - a note delay you record lives in the note itself, not in a command.
