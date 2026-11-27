# Glossary

The abbreviations and terms the rest of the help uses, as a C64 musician meets them.

| Term | What it is |
|---|---|
| **6502** | The processor family of the C64, whose CPU is the 6510. The player is 6502 code. |
| **6581, 8580** | The two SID models: the 6581 of the first C64s and the 8580 of later ones. Their filters, combined waveforms and sustain levels differ. Song settings, **SID model**, picks the one the preview plays. |
| **AD, SR** | The two envelope registers: attack and decay in one byte, sustain and release in the other. |
| **ADSR** | Attack, decay, sustain, release: the [envelope](instrument.md#the-envelope-and-hard-restart)'s four settings, a nibble each. |
| **ADSR delay** | An envelope starting up to about 33 ms late, its rate counter waiting out a run of its LFSR - see [The ADSR delay bug](signal.md#the-adsr-delay-bug). |
| **Arpeggio** | A chord played as fast-alternating notes on one voice, from an instrument's Pitch or Arp lane or the `ARP` command. |
| **BPM** | Beats per minute. |
| **CC** | Control change: a MIDI controller's message, numbered 0 to 127. |
| **Clip** | A pattern placed on a voice's track. Repeats of one pattern are linked copies of one clip. |
| **Combined waveform** | Two or more waveforms switched on together. On the SID that is a waveform of its own, not a mix, and it differs between the two models. Noise combined with another waveform locks the noise - see **LFSR**. |
| **Cutoff** | Where the filter starts to cut, an 11-bit value on the SID. |
| **Cycle** | One beat of the C64's clock, 985248 a second on a PAL machine. The player's cost is counted in cycles a frame. |
| **DAW** | Digital audio workstation: Cubase, Ableton Live and the like. |
| **Envelope** | A voice's loudness over a note, set by its ADSR and started and released by its gate. |
| **FFT** | Fast Fourier transform: the scopes' spectrum mode. |
| **Frame** | One screen refresh of the C64: a fiftieth of a second on PAL, 312 rasterlines of 63 cycles. The player runs once a frame, or more under [Multispeed](settings.md#multispeed). |
| **Gate** | The control bit that starts a note's envelope when it goes on and releases it when it goes off. |
| **Glide** | A slide from one note's pitch to the next, GoatTracker's toneporta. |
| **Hard restart (HR)** | The envelope forced down for a frame or two before a note, so every note starts from the same state - see [Hard restart](instrument.md#hard-restart). |
| **Hard sync** | A voice's oscillator restarted by another voice's, the SYNC bit. |
| **Hex** | Numbers in base 16, written with a `$` - see [8-bit basics](eightbit.md#hex). |
| **Lane** | One of an instrument's programs - waveform, pitch, arp, pulse, filter, vibrato - stepping as the note plays. On the timeline, an **automation lane** holds commands at places in the song. |
| **LFSR** | Linear-feedback shift register: a register that shifts once a step and feeds part of itself back in, running through a long series of values that sounds random. Each SID voice's noise is a 23-bit one, and each envelope's rate counter a 15-bit one. **LFSR LOCKED** on a track header is a voice whose noise sounded together with another waveform: the noise register is zeroed, and the voice plays no noise until its TEST bit is set - as an instrument with TEST on its first frame does - or until **Reset chip**. |
| **Linked copy** | A clip playing the same pattern as another: an edit to one is an edit to all of them. |
| **MIDI** | The standard keyboards and controllers talk to a computer in. |
| **Multispeed** | A song whose player is called more than once a frame. |
| **Nibble** | Half a byte, one hex digit. |
| **Origin** | The tracker whose rules a song plays by - see [Origin](settings.md#origin). |
| **Packer** | What turns the song into the player's data, for the preview and the export alike, and refuses what will not fit - see [Capacity](caps.md). |
| **PAL** | The European TV standard, and the C64 built for it: 50 frames a second. |
| **Pattern** | The notes and commands a clip plays. |
| **Player** | The 6502 program in the `.sid` that plays the song. The preview runs the same one. |
| **PSID** | The `.sid` file format SID players load: a header with the song's addresses, then the player and its data. |
| **Pulse width** | How much of each cycle a pulse wave is high, a 12-bit value. |
| **Raster time** | The share of each frame the player takes, counted in rasterlines - see [Raster time](toolbar.md#raster-time). |
| **reSIDfp** | The SID emulation the preview plays through, the one sidplayfp uses. |
| **Resonance** | How much the filter lifts the frequencies around its cutoff, a nibble. |
| **Ring modulation** | A voice's triangle switched by another voice's oscillator, the RING bit, for bell-like sounds. |
| **SID** | Sound Interface Device, the C64's sound chip: three voices, one filter, one volume. |
| **Step** | One column of the clip editor's grid: one tick of the song. |
| **Sustain** | The level the envelope holds for as long as the gate stays on. |
| **TEST** | The control bit that stops a voice's oscillator and holds it at zero - see [TEST](signal.md#test-the-oscillator-held-in-reset). |
| **Tick** | The song's beat: one step of every clip, as many frames long as the [Tempo](settings.md#tempo-framestick). |
| **Tie** | A note joined to the one before it, with no new attack. |
| **Voice** | One of the SID's three sound generators, V1 to V3. |
| **Zero page** | The first 256 bytes of the C64's memory, which the 6502 reaches faster. The player keeps two bytes there - see [Zero page](export.md#zero-page). |
