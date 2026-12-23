# Preferences

**Edit > Preferences...**, or `Ctrl`+`P`, opens this window over the editor; `Esc`, `Ctrl`+`P` again or its **X** closes it. Its sections, down the left, hold what the editor keeps on this computer, never in a song or the undo history: **Editor** and **Audio** are on this page, [MIDI](midi.md) and [Keys](input.md) have their own.

The context-sensitive help pages guide you through the settings. **Help** in the window's header takes it away, and the **Song settings** and **Export** pages' help with it.

## Editor

### Theme

*Grey* leaves colour to the controls, the notes and states that need attention; *Navy* is the original blue-tinted look.

### Text size

100% to 200%. The controls keep their size; rows and boxes that hold text grow with it. 150% reads about as large as four `Ctrl+plus` presses, without growing the controls.

### Zoom

Scales the whole editor, controls and all, 50% to 300% in steps of 10%; `Ctrl+minus`, `Ctrl+plus` and `Ctrl+0` do the same anywhere.

### Music data in hex

The song's numbers that read in decimal otherwise, in hex, as Tracker writes them ([Hex](eightbit.md#hex)):
- commands' operands and velocities;
- the instrument panels' knobs and the speed table;
- Song settings' tempo, volume, calls a frame and voice rates;
- the pitch and arp tables' steps and the transposes, with their sign: `-02`, `+0C`;
- the [signal path](signal.md)'s readouts of the chip.

What is hex already stays hex.

### Clock

What the [clock](toolbar.md#the-position) on the toolbar shows: the playhead's time and tick, or its bar, beat and step with the locators and the record range. **Bars** can make the toolbar wrap in a narrow window. The transport's own window shows both.

### Normalise scopes

In the scopes' **WAVE** mode, gains the scopes to the loudest voice: they fill, but a quiet voice pumps in time with a loud one. Off, they share one fixed gain, so a quiet sound looks quiet. **OSC** and **ENV** keep a fixed gain. Not kept between runs.

### FFT tilt

Raises the [FFT analyzer](toolbar.md#scopes) and the scopes' **FFT** mode above 1 kHz and lowers them below, by this many dB an octave, with 1 kHz staying where it is. At **+3** pink noise reads flat, which is closer to how loud each part of the range sounds. At **0** white noise reads flat.

### FFT smoothing

Averages the [FFT analyzer](toolbar.md#scopes) and the scopes' **FFT** mode over this fraction of an octave around each point. **Off** shows each harmonic of a note apart; wider settings run them into one line, easier to read for a whole mix. A steady tone reads lower the wider it is, about 7 dB at **1/6** around 1 kHz and more higher up.

### FFT range

The levels the [FFT analyzer](toolbar.md#scopes) and the scopes' **FFT** mode show, in dB of full scale. Raise **from** to leave out the noise and the analyzer's own leftovers at the bottom: a narrow range gives the loud parts the height. Lines across the view mark the levels.

### Voice colours

Each voice's colour, wherever a voice is drawn in one. A swatch picks the voice the wheel changes: hue round the wheel, saturation out from its middle, brightness on the bar. Or type the hex value. **Reset** brings back the voice's first colour.

### Arp strike window

How close together the keys of one chord go down on a voice in [Arp mode](daw.md#the-three-voice-tracks) (its **A** lit). Keys within this many milliseconds of the first are one chord, which a take writes once, as an **ARP** on the chord's lowest note at the first key's step; a key down or up later changes the chord under the note, written as a tie with a new ARP. The keys of one change fall within the window of each other too, and a chord let go within it is written as the note's end alone, so lifting your hand writes no chords on the way. Playing along, the arpeggio starts on the first key either way, so the window adds no delay. In **As played** order, a chord's keys play from the lowest up, since which came first is chance.

0 to 250 ms.

### Name recorded arps

A take on a voice in Arp mode names each arpeggio it records by its chord, where it has no name yet: **maj**, **min**, **dim**, **aug**, **sus2**, **sus4**, **5** (a power chord: the root and its fifth), **maj6**, **min6**, **dom7**, **maj7**, **min7**, **dim7**, **min7b5**, **add9** and **dom9**, and an inversion as **maj 1st inv**, **maj 2nd inv** and so on. Only a chord whose lowest step is the ARP's note and whose steps rise or fall in order is named, so a name and its arrow always mean the same steps; any other order, voicing or chord keeps its offsets. A name you gave is never changed.

The arrow after a name - on ARP blocks and in the lists, whoever named it - points up where each step is above the last and down where each is below. It is worked out from the steps, not part of the name, so it stays right as they are edited.

A named arpeggio stays in the song's chord library, the Arp lane's list, until deleted there.

## Audio

### Driver

On Windows. **Windows audio** plays through Windows' own mixer, as other programs do, following its default device; **Interface driver** through an audio interface's own driver, for a lower latency. Pick yours under **Device**: SIDbase loads no other, and Windows audio plays on until you do.

An interface driver plays at the buffer its own control panel sets: the editor never asks for another, since many drivers keep what a program asks and hand it to every other program. Switching it stops the song.

Windows audio plays in its place when the driver:
- does not open, most often because the interface is switched off or another program holds it ([D03](errors.md#d03-interface-driver-not-opened));
- closed SIDbase the last time it opened ([D04](errors.md#d04-interface-driver-closed-sidbase)).

### Device

**System default** follows the computer's sound settings: headphones plugged in, or the device playing taken away, and the editor moves with them. Any other entry stays that device whatever the default becomes. Beside it, the device's channels and rate.

Opening the list looks for devices again. One picked that is missing at the start, or taken away while it plays, is listed as *not plugged in*, with [D01](errors.md#d01-output-device-not-found) in the status bar, and the default plays until it is back. Switching it stops the song, and so does the editor moving to another device itself.

With **Interface driver**, the list holds every driver installed, whether its interface is switched on or not.

On Linux there is no list: the sound system's own settings choose each program's device, SIDbase's too, and opening one behind its back would take it from every other program.

### Output

Which of the device's channels carry the sound. **All** sends it to every channel - on most devices, a stereo pair. On an interface with many, an output mixing several of them plays it louder than other programs, which play on the first pair; pick a pair - **1-2** is the first - and the rest play silence.

A pair the device lacks plays on every channel, so a pick made for one device is harmless on another. It changes at once, the song playing on.

### Low latency

Small audio buffers, so a key is heard sooner; beside it, how long a key takes now.

Where the audio system gives a program the buffers it asks for, a key takes under 10 ms, but every other program's sound runs in the small buffers too: a browser may crackle, a busy computer click. Where it keeps its own buffers whatever a program asks, Windows' among them, this changes little; with **Interface driver**, the driver's own panel sets the buffer. Switching it stops the song.

## Chip

How the emulated SID behaves: never in the song or the export.

### DAC leakage

A voice whose envelope reads 0 still passes its waveform faintly, so a silent voice hard-synced to an arpeggiating one plays that arpeggio. Measured on real C64s, **the 6581 does this, at about -43 dB, and the 8580 does not**: **By chip** leaks on the 6581 only, and **On** and **Off** force it. sidplayfp, VICE, JSIDPlay2 and WebSid play both chips without it. Not kept between runs.

## USBSID-Pico

SID chips on a USBSID-Pico board, played by the board's own clock, each write on the cycle the player made it, as a C64 plays the export. Kept between runs.

### Plays on

The board's SIDs are numbered as the board numbers them; beside them, the chips it reports. Switching stops the song.

While the board plays, the computer's audio carries only the metronome and the file window, held back to be heard with the board. The two are lined up as they leave the board and the computer, so anything only one of them goes through, such as a TV, wireless headphones or a digital mixer, puts them apart by its own delay.

A key is heard after about 30 ms, 20 with **Low latency**. While the computer's audio plays, a key waits as long as that audio takes to be heard.

The emulated chip plays instead, with [D05](errors.md#d05-usbsid-pico-not-playing) in the status bar, where the board:
- is unplugged, or used by another program;
- waits for its chips to be confirmed in its own configuration tool.

A live note can catch the ADSR delay bug on the board's chip, where the emulated chip is spared it.

### Hear

While the board plays: **The emulation** plays the emulated chip on the computer's audio and silences the board's voices, so the two compare on the same playback. It changes at once.
