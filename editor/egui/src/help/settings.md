# Song settings

**Edit > Song settings...** opens this page, switching to the DAW view from Tracker; `Esc`, or its tab clicked again, closes it.

The context-sensitive help pages guide you through the settings. The **Help** switch in the page's header takes the help away and puts **Player options** in its place; it switches the Export page's help, and [Preferences](preferences.md)', with it. A window too narrow for both shows the settings alone, and this help in the help window (`F12`).

Everything here is saved with the song, each change an undo step, but the metronome's note and volume, which this computer keeps. The editor's own settings are in [Preferences](preferences.md).

An entry with a cost ends with a table against its first choice: **Bytes** the exported `.sid` grows by, **Cycles** the player spends more a frame. The figures are rounded, measured on songs that use the setting; a choice with nothing in your song to act on costs nothing. All of them are on one page, [What the options cost](costs.md).

## Song

### Tempo (frames/tick)

Frames a tick lasts, so lower is faster. A step is a tick and a frame 20 ms: at 6, a step lasts 120 ms. Under *Whole player* multispeed it counts calls instead of frames. The song starts at this tempo; a **TMP** command changes it from there.

2 is the floor: a one-frame tick leaves no room for the hard-restart lead before a note. **Multispeed** goes faster. With **Swing**, this is the shortest tick.

### Multispeed

What a frame's extra calls to the player run.

- *Whole player* - every call plays the whole song, as in GoatTracker (**Calls a frame** sets how many): twice the calls, twice the tick resolution for twice the raster time. Tempos and tick lengths count calls, so more calls re-time the tune. Songs saved before this choice existed are on it.
- *Instruments* - the song steps once a frame, as without multispeed, and the extra calls step only the instruments' lanes - waveform and pitch, pulse, the Vibrato curve and the cutoff - at the [Voice rates](settings.md#voice-rates) below. A finished song keeps its timing while its sounds move faster. Vibrato, slides, glides and bend lines still move once a frame, and a note's first frame is its own.

Under *Whole player*, an extra call takes about as much raster time as the player does without multispeed. Under *Instruments*, it takes about two thirds as much.

- An *Instruments* call that steps a Vibrato curve or the cutoff takes more.
- Where an instrument steps its lanes at different rates, a call takes about as much as under *Whole player*.

### Calls a frame

Under *Whole player*: calls to the player a frame, 1 to 16. Tempos count calls, so this re-times the tune: at 2, a tempo of 6 plays as fast as 3 does at 1, with twice the tick resolution. An exported `.sid` sets the C64's timer to match.

| Calls a frame | Bytes | Cycles |
|---|---|---|
| 1 | - | - |
| 2 | +13 | about x2 |
| 4 | +13 | about x4 |

The 13 bytes set the timer up; each extra call takes about as much raster time as the player does without multispeed.

### Voice rates

Under *Instruments*: how often per frame each voice's lanes step, **V1** to **V3**, 1x to 16x. At 4x, the waveform, pulse, Vibrato curve and cutoff of whatever plays on that voice step four times a frame.

The song is called as often as the smallest number all three rates divide - 2x, 6x and 1x need 6 - and the row shows it, or over 16 the packer's reason in red. 1x on all three is no multispeed.

An instrument's lane can have a **Rate** of its own, beside its Speed in the instrument editor: 4x there is 4x on any voice, and the calls cover it, the row adding *with the instruments' own lane rates* when that raises them.

| Voice rates | Bytes | Cycles |
|---|---|---|
| 1x on every voice | - | - |
| faster on any voice | about +150 | each extra call: 2/3 to all of the cycles at 1x |

The bytes are mostly the player's code for stepping lanes between frames, 100 to 330, more where instruments have rates of their own. An extra call takes about two thirds of the player's raster time at 1x, up to all of it on busy lanes.

### Swing

A repeating pattern of tick lengths - a shuffle's long-short. **steps** is the pattern's length, 1 to 4; each step's box adds 0 to 7 frames to the **Tempo**, and the tick lengths that come out show beside them.

At tempo 4, *steps 2* with 0 and 2 plays ticks of 4 and 6 frames by turns. *steps 1* at 0 is no swing.

A **SWG** command changes the pattern from its step on, restarting it at its first step.

| Swing | Bytes | Cycles |
|---|---|---|
| none | - | - |
| any swing | +18 | +19 a tick |

The cycles are paid once a tick, not every frame.

### Master volume

The SID's one volume, 0 to 15, for all three voices. The filter mode, which shares its register, stays as the song has it. The song starts at this volume; a **VOL** command changes it from there.

### Filter voice

Which voice's cutoff program drives the filter: 1 to 3, or 4 for the song's global automation lane.

It counts only under the **Filter rule** *The owner voice seizes it* - CensorEd's, the default for CensorEd songs. There only this voice can start a cutoff program, and at 4 none can: the global lane's **CTO** commands own the cutoff. Under the other rules any voice with a cutoff program takes the filter.

### SID model

The chip the song is written for. The preview emulates it, and the exported `.sid` declares it for players to match.

The 6581's filter is far more aggressive and its waveform output not linear, so a song voiced on one can sound wrong on the other, the filter most. Pick the chip before shaping filter programs.

### Last clip wins

On, the song plays until the last clip on its longest voice ends, then every voice starts over together; a voice that ends sooner rings on, as in a gap between clips, and waits.

Off, each voice starts over at its first clip when its own clips run out, so voices of different lengths drift apart - right for a short clip repeating under a longer song. GoatTracker, SidFactory2 and SID-Wizard play songs this way.

With the locators on, their points win either way: every voice plays to the locator end point, a voice out of clips ringing on, and goes back to the locator loop point with the others. The export starts at the locator start point and sounds as the editor does when you play from there: the tempo, the filter and any sweep still running are as the song has them by then, and a note ringing into it is let go. With the locators off, the export plays the whole song.

On for a new song; songs saved before the setting, and imports, start off.

| Last clip wins | Bytes | Cycles |
|---|---|---|
| off | - | - |
| on | 0 to about 60 | - |

The bytes are the empty steps a voice that ends early plays to the end - none where every voice ends together. A locator start point past the top adds about 25 to 70, for what the song is in the middle of there.

## Hard restart

For a short window before a note - two frames, unless an instrument's **Gate lead** or **Stagger the gatetimers** on the **Export** page says otherwise - the envelope is forced down, so the note starts from a known state. Each instrument has its own **Hard restart** switch beside its envelope; these rows decide what the window does for all of them.

### Hard restart (HR)

*Off*, no instrument takes a hard restart, whatever its own switch says. Their switches are kept for when it is on again.

| Hard restart (HR) | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | +11 to +44 | - |

The bytes are the window's code. On average it costs no time a frame.

### HR ADSR

The envelope held through the window.

The release digit matters: 0 is right, and higher lets the SID's envelope delay back in, so a note can start late. For a SIDbase or GoatTracker song, `F000` or more also writes the gate before the envelope at a note's start, as GoatTracker's alternative player does; below `F000`, the envelope goes first.

The trackers' conventions: `0F00` standard, `FF00` Jeff, `0FF0` Randall and Jammer, `0F20` GRG, `0000` Cadaver.

### HR window

What the window does to the voice.

- *Stopped* - parks the voice on control `$08`, the test bit, which stops its oscillator; its waveform, pitch and pulse programs and its effect pause until the note. The cutoff program runs on.
- *Running* - the gate goes off, and the programs run on into the note, as GoatTracker's do.
- *Pulse held* - as *Running*, but the pulse program waits for the note, as SidFactory2's and SID-Wizard's do. One that an `NST` keeps running goes on from where it waited.

Audible on instruments whose whole sound is one frame.

| HR window | Bytes | Cycles |
|---|---|---|
| Stopped | - | - |
| Running | about -20 | about +10 |
| Pulse held | -17 to +5 | about the same |

Running the programs costs a few cycles a frame on average, up to about 250 where they are busy in the window.

### SID write order

The order a hard-restarted note's start writes the envelope and the gate, which decides whether the SID's envelope delay of about 33 ms engages - a sound composers shape, not a fault. An instrument made for one order can sound quite different under another, percussion most. Needs **Hard restart** on.

- *Delay-bug safe* - sustain and release after the gate, so the envelope starts at once: Cadaver's order, and CensorEd's.
- *Envelope first* - the envelope before the gate, which can engage the delay: SidFactory2's, GoatTracker's normal player's and SID-Wizard's.
- *Gate first* - the gate, then the envelope: GoatTracker's alternative player, which GoatTracker picks for an **HR ADSR** of `F000` or more.
- *Origin* - envelope first. A SIDbase or GoatTracker song with an **HR ADSR** of `F000` or more is gate first, and a CensorEd song delay-bug safe.

| SID write order | Bytes | Cycles |
|---|---|---|
| Delay-bug safe | - | - |
| Envelope first | +25 to +80 | about the same |
| Gate first | -8 | a few fewer a frame |

## Recording options

The transport's metronome, and how takes record.

### Time signature

The metronome's meter. A bar's first beat clicks an octave higher; **Ticks a beat** sets a beat's length. The player never reads it: the song plays and exports the same.

### Ticks a beat

The ticks a beat of the **Time signature** lasts. Together they set the ruler's bars and beats and the snap grid: at 4 in 4/4, a bar is 16 ticks, and a song written at eight rows a beat wants 8. In *6/8* a beat is an eighth. Beats count from the song's first tick and follow the tempo, the swing and **TMP** commands as played.

### Count-in

Bars of clicks before a take - **Play** with **Record** on and a voice armed with its **R** - whether the metronome is on or not. Plain playback never counts in. The clicks keep the tempo and swing where the take starts, so the beat runs on into the song. The toolbar shows **COUNT-IN**; Pause or Stop ends it.

### Count-in plays

*Clicks*: the clicks alone, the song waiting where the take starts. *The song*: the bars before that place play, clicked, and the take starts when the song reaches it - near the song's start, without those bars, the clicks alone.

### Click while recording

Off, the metronome falls silent once a take begins, after the count-in, and clicks again for plain playback.

### Loop takes

Recording between the locators. *New take each lap*: each lap played in becomes a take clip of its own, stacked on the last. *One take*: a lap played in replaces the take once it reaches the locator end point, or the record range's end; a lap left alone, or cut short by Stop, Pause or **Record** going off, keeps it - so loop until one is right. Also on **Record**'s double-click.

### Metronome note

The click's note, *C-0* to *A#7*, typed as `A-5` or dragged; a bar's first beat sounds an octave higher. The click is the editor's own tone over the chip: it takes no voice, shows in no scope and never reaches an export.

### Metronome volume

The click's level, 0% to 100%.

## Player options

Which player's rules the song is played by. **Origin** picks them, and each option below follows it until set on its own.

A player option changes the **player**: the preview is re-assembled around another code path, and the song packed to suit it.

**A rule can refuse.** Not every song can be played by every rule - the fused glide rule needs the CensorEd origin and a tempo that does not move. The preview then keeps playing the last version that built, and the packer's reason shows in red at the top of the page.

**A rule you cannot hear may still have moved.** A rule matters only where the song's data exercises it: with no filter program, the filter rule changes nothing you hear.

### Origin

Where the song came from, which picks the player whose rules apply: the pulse and effect order, the frame a gate change lands on, what the hard-restart window holds and the SID write order hang off it, and so does every option below left at its default. An older file with no origin gets one from what it contains when opened, and keeps the filter rule it was made under. One saved as SID-Wizard's before it had rules of its own opens as CensorEd's, whose rules it had.

- *SIDbase* - a song made here (**File > New**), a filter program routing the voices its own **V1 V2 V3** pick.
- *CensorEd* - a CensorEd 1.6 or 1.7 song, or one made here before SIDbase had its own origin. CensorEd's compatibility rules - the vibrato offset and the tick-frame skip - which the fused glide rule needs too.
- *GoatTracker* - no pulse step on a tick's gatetimer frame, and the effects run on the frame a voice reads its next note, in GoatTracker's full order.
- *SidFactory2* - driver 11's rules: the pulse program walks on the frame a voice reads its next note, a gate change lands the frame after its tick, and the hard-restart window holds the pulse.
- *SID-Wizard* - the pulse and the effects run on every frame, a gate change lands on its tick, and the hard-restart window holds the pulse. A tied or sliding note's new pitch comes a frame after its tick. An instrument's **Gate lead** is for its own notes, 1 frame or 2. Where notes start together voice 1 gets the filter, not voice 3, and an instrument with no pulse program keeps the pulse width its voice had.

| Origin | Bytes | Cycles |
|---|---|---|
| SIDbase | - | - |
| GoatTracker | about -15 | about -4 |
| CensorEd | about +40 | about +55 |
| SidFactory2 | about +130 | about +35 |
| SID-Wizard | about +50 | about +15 |

Each against the same song as a SIDbase song. A song made under one origin can be refused under another.

### Filter rule

Which voice drives the one filter.

- *The owner voice seizes it* - only the **Filter voice** can start a cutoff program. CensorEd's rule.
- *Any voice seizes it* - any voice with a cutoff program takes the filter, and the routing stays as the last program left it. SidFactory2's and SID-Wizard's rule, under which each instrument's **Routes filter** switch puts its own voice through.
- *Any voice, routing per program* - as above, but each program's rows hold their own routing, set by the **V1 V2 V3** beside a filter program in the instrument's lanes; a new filter program starts on low pass routed to V1. GoatTracker's rule.
- *The origin's default* - routing per program for SIDbase and GoatTracker, the owner voice for CensorEd, any voice for SidFactory2 and SID-Wizard.

| Filter rule | Bytes | Cycles |
|---|---|---|
| The owner voice seizes it | - | - |
| Any voice seizes it | about -4 | - |
| Any voice, routing per program | about -4 to +40 | - |

Under either *Any voice* rule the player spends more only where several voices' programs take the filter in turn, up to about 75 cycles a frame. Routing per program costs a few dozen bytes at most.

### Cutoff seed

What a filter program puts on the chip on a note's first filtered frame - the difference between a filtered note that clicks and one that does not.

- *Publish the head* - CensorEd's: the **Start** alone for that frame, under whatever pass band and routing the chip already has, and the program after it.
- *Fold the seed into the first step* - a new song's: the program's own first value, with its pass band and routing. A curve that opens on a ramp takes its first step from the **Start**.
- *Hold (nothing on the seize frame)* - SidFactory2 driver 11's: the seize frame keeps the old cutoff, and the first row lands a frame later. A curve that opens on a ramp carries on from wherever the last note left the cutoff.
- *No head at all* - GoatTracker 2's: the program's own first value, and a curve that opens on a ramp carries on from wherever the last note left the cutoff.
- *The origin's default* - the form each origin's own player has, as above; a new song's is *Fold*. A SID-Wizard song's is *No head at all*.

| Cutoff seed | Bytes | Cycles |
|---|---|---|
| Publish the head | - | - |
| Fold the seed into the first step | about -10 | about -2 |
| Hold (nothing on the seize frame) | about +5 | about +2 |
| No head at all | about -10 | about -2 |

The bytes are the song's filter programs, a few more or fewer with each form.

### Cutoff curves

How finely a filter curve sets the cutoff.

- *11 bits* - all the chip's bits, so a curve plays where it is drawn, between an 8-bit table's steps.
- *8 bits* - the top eight bits, as GoatTracker's player writes them.
- *Origin* - 11 bits for SIDbase, SidFactory2 and SID-Wizard songs, 8 for the rest.

Filter tables, the Filter panel's sweep and **CTO** are 8 bits either way, and **Low rastertime**, on the **Export** page, takes the song to 8 bits.

| Cutoff curves | Bytes | Cycles |
|---|---|---|
| 8 bits | - | - |
| 11 bits | about +20 | about +19 |

13 of the bytes are player code, the rest the curves' finer values. A song with no curve value between two 8-bit steps pays nothing.

### Cutoff Offset

What a **CTO** on a note's own step does to its filter program.

- *Off* - the program's first value overrides it a frame later, so it is never heard, as in GoatTracker 2 when a filter table starts by setting the cutoff.
- *On* - the program starts from the command's value and keeps its shape. A jump pushed past either end wraps round ([8-bit basics](eightbit.md)), and the status bar warns.

Needs **Cutoff seed** *Publish the head* or *Fold the seed into the first step*, a CensorEd song's and a new song's.

| Cutoff Offset | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | about +20 | about +1 |

Paid only once a **CTO** is on such a note: then 4 cycles more for each note that starts a curve and 6 for each jump in one - about 1 a frame on a bass that starts its curve every few steps. The bytes are player code.

### Glide rule

How a slide and a vibrato share a note.

- *Chain* - GoatTracker's toneporta: no vibrato while the note slides, and the note stays straight once it arrives, until the next note.
  - Under CensorEd's rules the instrument's vibrato starts when the slide arrives.
- *Fused* - the slide plays from the song's vibrato curves, and the note has no vibrato. Needs the CensorEd origin and a tick length that never changes.
- *Origin* - the chain.

| Glide rule | Bytes | Cycles |
|---|---|---|
| Chain | - | - |
| Fused | -140 to +700 | - |

*Fused* removes about 115 bytes from the player's code and puts the slides into the song's vibrato curves: from about 20 bytes to several hundred, by how many slides there are.

### Bend lines

How a pitch bend moves between its dots.

- *Frequency* - the SID's frequency moves the same amount every frame, as a slide does in every SID tracker - so a long line runs ahead of the one drawn: an octave up is seven semitones up half-way, and three octaves bend up to nine semitones off.
- *Pitch* - the pitch moves the same step every frame, so the line sounds as drawn and lands on its dot on time. A line too fast to hold straight in pitch - say an octave a second from the sixth octave - or longer than a few seconds still moves in frequency; the clip editor draws every line straight under *Pitch*.

With **Layered pitch** on, every line moves in frequency.

| Bend lines | Bytes | Cycles |
|---|---|---|
| Frequency | - | - |
| Pitch | about +100 to +220 | -20 to -40 a line |

On a song with bend lines: about 85 to 170 bytes of player code and a few of song data for each line. The cycles are a bending voice's while its line moves; a frame where several lines end together can cost more than under *Frequency*.

### Layered pitch

Whether a pitch bend rides on top of everything else that moves the pitch.

- *Off* - a bend line takes over while it runs: the vibrato stops, a Vibrato or slide command on the note cuts it short, and a pitch program still stepping puts the pitch back on every step, so the bend is hardly heard.
- *On* - the vibrato, the commands and the pitch program go on underneath, the bend is added on top, and every line lands on its dot on time. A bend is measured from the note itself, so on a pitch program's other notes it comes out narrower above the note and wider below: two semitones up is about one on the octave above.

*On* costs time every frame of a song with a bend, more where a line moves over a vibrato: fine for a song that plays alone, such as a compo entry, less so beside a demo or a game.

| Layered pitch | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | -190 to +20 | +20 to +155 |

Its code takes the place of *Off*'s bend and slide code, so the player grows little or not at all, and shrinks where the song's slides become bend lines. About 20 cycles a frame while no line moves, 40 while one moves over a plain note, and 100 to 155 with a vibrato, a command or a pitch program under the line.

### Vibrato centring

Whether a Vibrato with an odd Rate swings evenly about the note; an even Rate always does.

- *On* - an odd leg takes a half step first, as SidFactory2's does.
- *Off* - an odd leg swings one step low, as GoatTracker's and SID-Wizard's do.
- *Origin* - off for SIDbase, GoatTracker and SID-Wizard songs, on for CensorEd and SidFactory2 songs, so imports sound as they did in their own tracker.

| Vibrato centring | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | +19 | - |

Only a song with a Vibrato pays, and no time a frame on average.

### Arpeggio lane

Whether instruments get an **Arp** tab.

- *On* - a second pitch lane at its own speed, added to the note: SidFactory2's T3 arpeggio. Where the Pitch lane's row is relative 0 the arpeggio sets the pitch; any other Pitch row wins.
- *Off* - no **Arp** tab and no arpeggio in the player. An instrument's arpeggio lane stays in the song, unplayed, for when it is on again.
- *Origin* - on for SIDbase songs and SidFactory2 imports, off for the rest. A SIDbase song saved by an older SIDbase opens on *Off* if it has an arpeggio, so it sounds as it did.

| Arpeggio lane | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | +110 to +440 | +35 to +155 |

Only where an instrument has an arpeggio: 129 bytes of player code and the arpeggio programs. The cycles grow with how many voices play one and how fast it steps.

### 1st Frame Arp

How long an arpeggio's first step lasts.

- *As long as the rest* - the **Arp** lane plays as drawn, from the note's first frame.
- *A frame shorter* - SidFactory2's: at the fastest speed, the first step is first heard when the lane loops back to it.
- *Origin* - a frame shorter for SidFactory2 imports, as long as the rest otherwise.

An **ARP** on a step where no note starts - an empty step or a tie - changes the sounding note's arpeggio, its first step as long as the rest either way.

| 1st Frame Arp | Bytes | Cycles |
|---|---|---|
| As long as the rest | - | - |
| A frame shorter | -3 | - |

### Sticky ARP

Whose arpeggio an **ARP** command sets.

- *Off* - the sounding note's; the next note plays its own instrument's.
- *On* - the voice's: every later note plays it, whatever its instrument, until the next `ARP`. An empty `ARP` ends it.

| Sticky ARP | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On | +26 | +9 a note start |

Only a song with an `ARP` pays: a few bytes more where one is on a step with no note or is empty, and the 9 cycles on every note start of every voice, arpeggio or not.

### Frequency table

Which note table the song ships, heard as its tuning.

- *GoatTracker* - the static table in GoatTracker's own exports.
- *SidFactory2* - driver 11's: 62 of its 96 notes sit a unit or more from GoatTracker's, up to about 1.7 cents.

**Generate the frequency table**, on the **Export** page, makes GoatTracker's table at init, so it is refused under *SidFactory2*.

### Tuning

Every note of the table above, moved by this many cents, up to a semitone either way: for a tune that plays between the semitones. It costs nothing, the table being the same size either way.

A note moved past the SID's highest frequency plays at it: the top one or two of the table.

**Generate the frequency table** makes GoatTracker's table as it is, so it is refused on a tuned song.

### Buffered writes

When the player's writes reach the SID.

- *Off* - each register as soon as it is worked out, so where in the frame a write lands moves with how busy the frame was before it, a later voice more than the first.
- *On* - through a buffer; [Buffer](settings.md#buffer), below, sets when it reaches the SID.

| Buffered writes | Bytes | Cycles |
|---|---|---|
| Off | - | - |
| On, Full | +11 | about +350 |
| On, Per voice | +73 | about +230 |

Paid every frame, and on a multispeed song every call.

### Buffer

Which form **Buffered writes** takes.

- *Full* - each frame starts by copying all 25 registers to the SID, GoatTracker 2's full buffering: every register lands on the same cycle every frame, and the song plays a frame (20 ms) later. Some six rasterlines a frame.
- *Per voice* - each voice's seven registers go together once the player is done with that voice, with no delay, the filter and volume as they are worked out: GoatTracker 2's buffered SID writes, and GTUltra's export unless told otherwise. A voice's registers keep their order and spacing, but where in the frame they land still moves with how busy it is. Nearly four rasterlines a frame.

| Buffer | Bytes | Cycles |
|---|---|---|
| Full | +11 | about +350 |
| Per voice | +73 | about +230 |

Against **Buffered writes** *Off*, every frame, and on a multispeed song every call.

### Quantize

How a recording places the notes played.

- *Off* - on the step played in, as many frames late as played - its note delay - so the take plays back as played.
- *On* - on the nearest step.

A note can be as late as a step's frames, less one, less the longest **Gate lead** of its instruments: 3 frames at tempo 6 with a gate lead of 2, 1 at tempo 4, none at 3. Later than that, it goes on the next step where that is nearer, or else as late as it can. A note delay moves the note's whole start, the gate off before it too, and the note ends where it would have, so it sounds that much shorter.

**Quantize** on a clip's right-click menu puts its notes back on their steps afterwards. The clip editor starts a note's bar where it sounds; Tracker shows the frames as a digit beside the note.

| Quantize | Bytes | Cycles |
|---|---|---|
| On, or no note delay in the song | - | - |
| Off, with note delays in the song | about +230, and 2 a note delay | about +3 to +13 |

Nothing until the song has a note delay; then about 3 cycles a frame while none plays, and around 10 while they do.
