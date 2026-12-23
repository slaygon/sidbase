# The instrument editor

A SID instrument is not a synth patch: it is a small program the player runs once a frame - fifty times a second - stepping through tables that drive the chip's pitch, waveform, pulse width and filter.

**Click a panel's header to fold it.** Envelope, Instrument, Vibrato, Pulse, Filter and Speed table fold to their headers; **LANES** folds sideways to a strip and gives its width to the panels beside it, the Frames view included. Folds are stored with the page (**View > Shortcuts page...**).

**Drag a panel by its header to move it.** The same six panels drop into the gaps between panels. While there is one column, a **+** between it and LANES starts a second, which goes when its last panel leaves it. Where there is no room for both columns beside LANES - or its strip, while it is folded - the second column goes under the first, after a line marked *second column*. The panels' places are stored with the page too.

**Drag LANES' right edge to widen it**; where the panels to its right run past the window's edge, the instrument list narrows first, then a scroll bar along the foot of the panels scrolls to them. LANES goes no narrower than its lane tabs and not past the window's edge; double-click the edge to put it back. The width is kept between sessions.

**The envelope column and LANES each scroll on their own** where the window is too short for them.

**Double-click a knob to type its number.** The box under it gives the knob's range - `0-F` on an envelope knob, `000-FFF` on the pulse width - and takes hex as the knob shows it, with or without its `$`. A number out of range goes in as the nearest end. The **PW** and **Cutoff** range knobs have a field each for **Start**, **Min** and **Max**, `Tab` between them; a Min typed above the Max raises the Max, and a Max typed below the Min lowers the Min. Right-click an Envelope or Vibrato knob to bind it to a MIDI controller ([MIDI](keyboard.md#midi) on the Keyboard page).

## The instrument list

Double-click a row to rename it, or right-click it for **Rename**. The same menu has **Copy**, **Paste**, **Duplicate**, **Save to file...** and **Load from file...** - see [Instruments between songs](instrument.md#instruments-between-songs).

**Sort by name**, on the same menu, numbers the instruments in name order, A to Z, with a number in a name read as a number (`Bass 2` before `Bass 10`) and unnamed ones last. Every note keeps the instrument it plays, so the song sounds the same; the numbers Tracker shows change.

**Several at once.** `Ctrl`+click picks or unpicks a row, `Shift`+click every row from the last one clicked. Picked rows are washed blue, the one open in the editor underlined, and the header reads **N PICKED**; its **x** goes back to the open one alone. With several picked:

- **Copy** and `Ctrl+C` copy all of them, and **Paste** puts them over the row and those after it, adding new ones past the last. **Duplicate** adds a copy of each after the last instrument and picks the copies.
- A knob or switch on the **Envelope**, **Instrument**, **Vibrato**, **Pulse** or **Filter** panel - a source, a filter sweep's or a generator's knob, and a MIDI controller on them, included - sets that one value on every picked instrument, each keeping the rest of its own, as one undo step.
- **LANES**, one instrument's programs, is dimmed and takes no edits, though its tabs still show each lane. A program several instruments share changes for all of them.

**A new instrument sounds**: a square lead, so the first key after **+** or **File > New** plays. It costs the song nothing until a note plays it.

Each row's underline is split into its lanes, in the lane tabs' order - **Waveform**, **Pitch**, **Pulse**, **Filter**, **Vibrato**, and **Arp** where the song uses it - **green** where the lane has a program and **red** where it is empty, as over the tabs.

A row washed **dim red** is an instrument no note in the song plays: the export leaves it out. Your keys still play it while the transport is stopped; playback plays exactly the export.

Small **dots in the voice colours** on a row, one per voice, mark the voices sounding that instrument now. `F9` flashes every clip in the arrangement that sounds the selected instrument.

**Not 16:**

CensorEd 1.7 packed the instrument number into a control nibble, so a song held 16 instruments; SIDbase's player takes it as a byte of its own, and **the cap is 64**. At 64, **+** and **Duplicate** are greyed out.

## Instrument solo

A row's **S** silences everything but that instrument - *wherever in the song it plays*, on all three voices. Solos add up; a **SOLO n** chip in the panel header counts them, and its **x** clears them all.

Solos are saved with the song, as the tracks' mute and solo are, and like them are not an edit: no undo step, and the song is not marked as changed.

## Instrument mute

Beside the **S**, an **M** mutes the instrument wherever the song plays it; its name dims. A **MUTE n** chip in the panel header counts the muted, and its **x** unmutes them all. An instrument solo wins over the mutes, as a track's solo does over the track mutes. Like the solos, mutes are saved with the song and are not an edit.

## Percussive

The **diamond** at the end of a row marks the instrument **percussive**, filled while it is, for the clip editor's **drum view**, which draws its notes as diamonds on one row, whatever note they play (see [The drum view](clips.md#the-drum-view)). A click on it is an undo step and does not open the instrument.

The **INSTRUMENT** panel has the same switch, **Percussive**, at its foot, and beside it the row the notes are drawn on: with **Auto** lit, the note the song plays the instrument at most - the lower of two played as often - following the song; with Auto off, the note in the field (`C-1`, `F#2`). A first mark starts on Auto; a mark removed keeps its note and Auto for next time. The mark is the editor's alone - the player and the export never see it - and goes with the instrument when it is copied or saved to a file.

## Instruments between songs

**Copy** places the instrument in `.sidins` format on the system clipboard, which can be shared on chats, or pasted into a different project. With the last click in the instrument editor, `Ctrl+C` copies the open instrument, `Ctrl+V` pastes the system clipboard's instrument over it - copied here, or posted by someone - and `Up` / `Down` open the instrument above or below, for the next key to audition. **Paste** overwrites the selected instrument. **Duplicate** adds a copy of the row's instrument after the last one.

**Save to file...** writes the row's instrument as a `.sidins` file, **File > Save all instruments...** every instrument of the song to one. **Load from file...** loads over the row, **File > Load instruments...** over the open instrument, from:

- a `.sidins` - one instrument, or a set saved with Save all;
- a `.sidbase` song - its instruments;
- a GoatTracker 2 `.ins`, read as the GoatTracker import reads that instrument in a song. One whose tables jump to a row the file does not hold is refused: GoatTracker saves only the instrument's own rows, and the rest of the program stays in the song it came from.

A file with one instrument loads straight over; one with several opens a list: **hovering one plays it** over the instrument - stopped, as a held note on your play-along voice; playing, in the song - **a click puts it there**, and **All** puts every one in, slot for slot from that instrument on, adding slots past the end of the list. `Esc` or a click outside closes the list with nothing changed.

What comes in brings its programs as copies of its own, so editing it changes no other instrument; programs are shared from the waveform list and the curve gallery. A curve whose name the song already uses comes in under a new one. An instrument made under another song's rules plays by this song's: its generated vibrato and sweep are generated again for them.

## The envelope, and hard restart

The four knobs - Attack, Decay, Sustain, Release - and the graph edit the same two bytes. The chip takes the envelope as a note starts, so a change is heard from the next note.

The graph has a **fixed time axis**, not drawn to time: attack and decay grow from the left, release from the right, the sustain plateau between, so each handle moves linearly with its nibble.

Under each knob is its number: how long the attack takes, the decay down to the sustain level and the release from it, and the sustain level as loudness on the song's chip. The sixteen rates are hand-picked times, not an even scale. They were picked out by Bob Yannes, the creator of the SID chip, by timing them by ear, based on a Sequential Circuits Pro-One. Where the next value up is a big jump the knob shows it - decay 8 to 9 is `x2.5` slower, where 7 to 8 is a quarter - so a short note on decay 9 can still be falling, and louder, where on decay 8 it has reached its sustain level. On the 6581 the sustain levels are uneven too; hover a number for the steps around it.

**On a note**, under the graph, is the envelope over one real note, in real time and as loud as it sounds: the note the Signal path plays on its **still** source, held for its **hold** in clip steps - drag the marker where the gate falls to change it. The line is what the chip did; the shaded band, what the same note could do after whatever played on the voice before - the SID never resets the counter that times its envelope's steps, so the first step after the gate rises or falls can wait up to 33 ms. A line under the strip shows whether the attack and the release start on time, or how many ms late. Hard restart makes the attack the same every time - on time, or a whole 33 ms late where the song's SID write order puts the envelope in before the gate - and a release after a slower decay can still wait, by an amount the note's length decides.

**SID quirk:**

The SID's envelope has only **three states**: attack, decay-sustain, release. In decay-sustain the counter falls to the sustain level and holds there, which is why the signal path labels a held note `S` rather than inventing a fourth stage, and why the envelope can be *late* in ways the four numbers never show. See [The ADSR delay bug](signal.md#the-adsr-delay-bug).

### Hard restart

Hard restart forces the envelope down for a short window before a note, so the note starts from a known state rather than wherever the last one left it.

It is built in rather than written in the tables: a window of two frames, or of the instrument's Gate lead, this toggle opting an instrument out. Off, it also lets the exported `.sid` link a leaner player.

The **Gate lead** counts back from the note that comes after the instrument's. In a SID-Wizard song it counts back from the instrument's own notes, and is 1 frame or 2.

## The lanes

The bar over each tab - **Waveform**, **Pitch**, **Pulse**, **Filter**, **Vibrato** - is green where that slot has a program, red where it is empty. The open tab is stored with the page (**View > Shortcuts page...**), so one key can open the Waveform lane and another the Pitch lane, listed in the View menu as *Instrument: Pitch*.

Each lane is a sequence of steps that advances as the note plays, and the lanes are **independently addressed**, each with its own start, length, loop point and speed - where classic SID trackers lock them to one clock, and a two-step waveform alternation forces the pitch table to a multiple of two.

Each lane's editor is shaped to what its data *means*:

| Lane | Editor | What it drives |
|---|---|---|
| **Pitch** | Signed semitone offsets around a unison centre line, with a **FIXED** strip beneath for absolute-pitch steps | Arpeggios, slides, drum pitch envelopes |
| **Waveform** | A toggle matrix - a column per step, a row per SID control bit in hardware order: Noise / Pulse / Sawtooth / Triangle, then Test / Ring / Sync / Gate. A waveform that is on is drawn as itself, in cyan; the four control bits are dots | The control register, per frame |
| **Pulse** | A curve | Pulse width |
| **Filter** | A bar grid, or a curve | Cutoff, when this instrument drives the filter |

A lane is **resized** by dragging its right-edge grip, a `len N` preview showing as you drag, or a step at a time with **-** and **+**; the **Speed** knob sets how many frames each step is held.

The **Waveform**, **Pitch** and **Arp** lanes have a **box** over each step to type its value in: the Waveform byte in hex, the first frame in a box of its own; on Pitch and Arp the semitones, or a fixed step's note. `Tab` and `Shift`+`Tab`, and `Left` and `Right` at either end of what you typed, put the value in and go on to the next box. On the Pitch lane a note's name - `C-4`, `C#4` or `c4` - makes the step a fixed one, and a number, `0` included, makes it an offset again. A box's red **x** takes its step out of the lane, as one undo step: the steps after it close up, and the loop keeps to the same steps. A box too narrow for its value and an x shows the x under the pointer, and a lane keeps at least one step.

The **Pitch** and **Arp** lanes, and a **Filter** lane that is a table, have a **Fit | Full** switch for the values up the side, as a curve's plot has: **Fit**, where a lane opens, frames the lane's own values with room around them - two octaves at least on Pitch and Arp - and refits as you edit; **Full** shows all of them, -64 to +63, or `$00` to `$ff` on the Filter. `Ctrl`+`Shift`+wheel zooms at the pointer and a middle-button drag moves the values up and down, either turning both off. A bar dragged past the top or the bottom goes on into the values beyond, and `Ctrl`+wheel widens the columns.

Under each lane runs its **loop**: grey over the steps played once, green over those that loop; its round handles move the start, the loop point and the end. Where the start and the loop point share a step, the loop point's handle is just right of the start's.

**Rate**, beside Speed (in a curve's header, a curve having no Speed), is how many times a frame the instrument steps the lane: **Voice rate** follows the voice it plays on (Song settings, **Voice rates**), 4x is four times a frame, and 1x is offered only where Voice rates puts a voice above it. A rate set turns the field green. A fast arpeggio over a slow sweep, or one snappy drum on an ordinary voice, needs no re-timing of the song, which still steps once a frame. The rate is this instrument's even on a shared program, and **Pitch** and **Waveform** share one, as the player walks them together. Speed and Rate combine: a step held for two frames at 4x lasts half a frame. Rates play under Song settings' Multispeed **Instruments**: on a song that calls the player once a frame, setting one switches Multispeed there, which plays the song exactly as before; on a song that calls the whole player several times a frame the field is greyed, since switching would re-time it.

The big **+** on an empty lane starts a program of **one step**: a pitch step of 0, a waveform step of triangle and gate, a filter step at `$30`. A program's cursor walks as soon as its steps differ: steps all the same play as one, and the cursor stays on the first.

A new instrument's arpeggio **repeats**: a pitch program of 0 and +12 plays note, octave, note, octave. **Pitch accumulates**, in the instrument's settings, starts each lap where the last one ended, so the same program climbs an octave a lap - CensorEd's behaviour, and what a new instrument in a CensorEd song still does.

**Learn chord**, beside the Speed knob on the **Pitch** lane - and on the **Arp** lane where the song has one - writes an arpeggio from a chord played on your computer's keys, a MIDI keyboard or the piano along the foot of the window: each key a step, in the order pressed, in semitones from the first key, which is 0 - C, E and G make 0, +4, +7. It plays as you build it, as the lane will, on one voice: each key added joins the figure and starts it again from the top, at the lane's own speed, looping over however many keys. An empty lane gets a program on the first key. Letting go of a key while others are down keeps the chord; once every key is up, the next key starts a new chord in its place, each chord one undo step. On the Pitch lane it switches **Pitch accumulates** off, so the chord repeats rather than climbs. On the Arp lane the first key is the first step heard - a frame shorter than the others under the song's **1st Frame Arp** setting's SidFactory2 rule, which at the fastest speed plays it only from the second lap. While it is on, the keys write the lane and play nothing else; opening another lane or instrument stops it.

### Lanes are shared, and the header says with whom

Lanes live in a pool, so one lane can back many instruments: **(used by N)** in the lane header counts the instruments playing the program in view, and hovering it shows them.

**An edit reaches all of them.** Steps, loop and length change for every instrument on the lane; **Clone** puts this slot on a private copy, leaving the others as they were.

**Clear** removes the program from this instrument alone, as if it never had one; the others keep it. A pulse or filter sweep's rate goes to 0 with it, and a vibrato generator's depth, so its panel shows what now plays. Clear is refused, dimmed, on the last instrument with a waveform program a **Re-point** command jumps to.

On a waveform lane, the box at the right of the header lists the song's **waveform programs** beside the matrix - on its left, over the matrix, in a window too narrow for that. Each is drawn as a miniature matrix and listed once however many lanes hold it; programs that merely look alike are listed apart. **Hover** a program to hear it on this instrument, and **click** to keep it; pointing at the instrument's own program, pressing Esc or clicking anywhere else puts the original back, and only the click is recorded, as one undo step. The first frame stays as it was, moving to **Own** if the program starts on a different one. When other lanes hold exactly this instrument's program, the header shows `= N more`, and picking its own entry shares one of them. A program it can't take is dimmed and never plays on hover; hover it for the reason.

On the **Arp** lane, **New** gives this instrument a new arpeggio of one step. Any other instrument playing the old one keeps it.

On the **Arp** lane, the box at the right of the header lists the song's **arpeggios** the same way - this instrument's own first, then the named ones A to Z, then those with no name - each with its name, if any, over its offsets - `+12 +7 +3 0` - the steps played once dimmed, those that loop bright, its speed under them. An arrow after a name points up where the steps rise in order, down where they fall. **Keyboard**, at the top of the list, lights each one's notes on a keyboard, played from C (the dot). **Guitar**, beside it, draws each as a guitar chord played from C, in standard tuning, on a chord chart with the low E at the left. The chord has the arpeggio's notes in a guitar's octaves, the note it is played from lowest wherever the arpeggio plays that note, in the lowest place on the neck four fingers can play it. Click the lit one again for the offsets. Hover and click work as for waveform programs, and every arpeggio can be taken; the instrument then plays it at its speed, and an edit to it reaches every instrument playing it until **Clone**, whose copy has no name until you give it one. An instrument with no arpeggio has the box too, above **Learn chord**.

**Name** an arpeggio in the field at the top of the list and it joins the song's chord library: it stays in the list when no instrument plays it, as `x0`, for any instrument to take, until deleted. An entry's **x** deletes the arpeggio from the song, named or not, leaving the instruments playing it with none, as one undo step. Every arpeggio in the list also plays from a clip with the **ARP** command, and one an `ARP` plays stays until the `ARP` is taken out, its x dimmed. An instrument pasted or loaded with an arpeggio whose name the song already has brings it in unnamed.

Sharing never changes what the tune costs - identical programs are packed once whether or not they share a lane - only what an edit reaches.

### The first frame is special, so it has its own column

A note's first frame is not a step: the program starts on the frame *after* it, so its column is narrow and set off by a separator.

It has the same eight toggles as any other column, and the **First frame** buttons in the lane header set where its byte comes from:

- **Shared** - the waveform program's own byte, which travels with the program: change it and every instrument playing the program starts on it too.
- **Own** - this instrument's alone, so one instrument can enter a *shared* program on another control byte without cloning the whole program.
- **Carry** - keep what the previous note left in the control register and move only the gate. The waveform toggles show dashes: the waveform is carried. A legato line holds one sound across its notes this way.

A pitch lane has no such column: a note's first frame writes no frequency, so nothing reads that cell.

A lane whose **loop returns to its own first cell** is the exception: from the second lap the program does play it, so it stays in the grid as an ordinary step, tinted like the first-frame column because the note still enters there.

An empty slot shows a centred **+** for each kind it can hold: a curve on a Pulse or Vibrato slot, a table or a curve side by side on Filter, a table on the others. A new pitch table is one step. The engine runs the pitch and filter lanes only alongside a waveform, so adding a pitch program adds a default waveform program for it, and shrinking the waveform lane to nothing cascades the other way.

## Curves

A pulse or filter lane can be a **curve** instead of a table of raw bytes: rows of a direction and a rate held for some frames, with a loop point, drawn as a plot you edit by dragging its dots. The view shows the program two ways at once:

- the **plot** - the shape, the looping section shaded and marked `repeats`;
- the **row table** - each row's type, value, duration and the value it lands on.

Above the plot, **Fit**, which a lane opens on, keeps the curve filling the plot both ways as you edit, and **Full** shows the whole range up the side. Zooming by hand (Ctrl+wheel for the frames, Ctrl+Shift+wheel for the values) turns both off.

A **filter** curve that opens on a jump starts on that jump. One that opens on a ramp starts from the instrument's **Start**, the Filter panel's knob, wherever the song's **Cutoff seed** uses it, as a new song's does: the plot is drawn from it, and dragging the first dot moves it. Without the seed - in a song played by GoatTracker's or SidFactory2's rules - a note enters the curve at whatever cutoff the chip holds, and dragging the first dot starts the curve on a **jump**, as those trackers' filter tables start on a set. A new filter curve starts at `$080` and rises to `$380` and back, where a low pass is clearly heard on either chip; a new filter table holds a steady `$30`.

The `repeats` part is drawn as the loop plays: each row carries on from where the last left off, so a loop whose rise and fall don't cancel starts every lap higher or lower than the one before, and wraps round at the end of the range (see [Wrapping round](eightbit.md#wrapping-round)), drawn as a dashed break.

The **Absolute | Relative** switch above the plot sets what a drag does to the dots after the one held. **Absolute**, the default, moves that dot alone, re-timing and re-sloping the rows either side, so every other dot stays put and a loop's end stays where the loop comes back. **Relative** moves the dots after it along, as each row carries on from the one before - which is also how a loop gets pulled out of balance. The editor remembers which you use.

**Click** the line to add a dot, **double-click** a dot to remove it. With **shift**, a dragged dot moves an eighth as far as the pointer and lands exactly where you leave it, even if shift comes up a moment before the button. **Right-click** a dot or the line for:

- on the line: **Add a dot**, and **Add a jump to** the value under the pointer, on that frame - on a jump's own frame, on the frame after it, everything after it playing a frame later;
- past the curve's end, where the plot draws it repeating: **Add a jump to** - the curve holds where it ended up to that frame and jumps to the value there; the loop stays where it was, so the new step plays in it, as a table's loop takes the steps added after it;
- on a dot: **Make it a jump** - the dot stops following the line into it, so dragging it makes the curve jump there - or, on the first dot, **Start with a jump**;
- on a jump: **Make it a ramp**, sliding into its value; drag this dot or the one before it sideways to lengthen the slide;
- **Loop from here**, and **Hold from here** - the curve stops at this dot and holds its value, as a drum's filter usually wants;
- **Set to the loop's value** - the dot takes, exactly, the value the curve first lands on at the loop's start, so a loop that ends on it comes back round where it began. Where a ramp's even steps cannot reach it exactly, the dot before moves the little it takes - a few units, or a frame or two where the frame counts leave no other way;
- **Remove**.

Each is one undo step, and under **Absolute** none moves another dot but a jump added on a jump's frame. Making a jump or a ramp changes nothing heard until you drag, so the entry is dimmed where it would change a lap of the loop - one that comes back to that dot at another value than the first time. A jump the loop sits on, at the curve's end, becomes a ramp on **Hold from here**. A curve that holds at its end draws no dot past its last one. In a view zoomed by hand, the plot grows to show an edit that takes the curve past its top or bottom.

**Pick several dots to move them together.** Click one and **shift**+click others, or drag a band across them from an empty part of the plot, with **shift** adding to the pick; a click on an empty part lets them go. Dragging one moves them all, with **shift** for the finest steps; dragging a dot not picked moves it alone. Under **Absolute** the dots not picked stay put; under **Relative** the dots after each come along. Jumps moved later leave the jump before them holding its value up to them - room to add a step in - and a jump straight after them, with no frames to give, moves along. The first dot never moves sideways, so a pick that holds it moves only up and down. `Delete` removes the picked dots in one undo step, leaving a straight line across each run of them, as a double-click does across one dot; the first dot, and the end of a curve that ends on a ramp, stay. A line longer than a ramp holds, 250 frames, is pieces joined by a dot, and the status bar tells you (I02).

**Right-click a row** - its block in the strip under the plot, or its line in the table - for the menu of the dot it starts from: **Loop from here**, **Hold from here** (where the row begins), **Remove**, and on a filter curve that row's **Filter from row N**. A ramp straight after a jump starts from the jump's own dot, which nothing takes out, so its menu has no **Remove**.

The table's rows **drag** too, as their dots do: up and down for the value a row ends on, left and right for how long a ramp runs, with **shift** for finer steps. A jump one frame long, a sliver on a long curve's plot, is a whole row here.

**Double-click** a number in a row to type it - a jump's value, how much a ramp climbs each frame, how many frames it runs, or where it lands - as the row shows it, a pulse width or a cutoff in hex, with or without its `$`. It goes in as dragging the row there would, so under **Absolute** every other dot stays put, and it lands exactly, as **Set to the loop's value** does.

The keys then move on through the rows, putting in what you typed: `Tab` and `Shift`+`Tab` to the next and previous number - the value, the frames, where it lands, then the next row's - `Up` and `Down` to the row above and below, in the same column or the nearest it has, and `Left` and `Right` to the number before and after from either end of what you typed, or at once while the number is still picked whole.

**Rest the pointer on a block** of the strip under the plot for a **close-up** of that row over the graph: its own frames and a few of its neighbours', its values filling the plot. It follows along the strip, and stays on its row while you work on the plot, where every gesture works, the right-click menu and shift too; it zooms back out when the pointer leaves the plot, or on Esc. Frames before a curve's first, wherever the plot shows them, are shaded: nothing happens there. A filter jump keeps its value to half a step, finer than the chip plays it, and the ramps after it carry the half on.

Under that strip runs the curve's **loop**, grey over the rows played once and green over those that loop, with one round handle on the row the loop comes back to: drag it, or the line anywhere, onto another row. A curve runs from its first row to its last, so its ends are plain marks, not handles.

Pulse width is the chip's full **12 bits**, `$000` to `$fff`.

A filter curve's values are the chip's **11-bit** cutoff, `$000` to `$7ff`, as the Signal path shows it, with a fraction of a step kept underneath: a slow sweep can climb a quarter of a step a frame, `+0.25/frame` in the row table, and a finer slope shows two decimals, `-21.34/frame`, or `/f` where the cell is too narrow for the word - double-click it for the exact number. A drag lands on whole steps; hold **shift** for the fractions between them. Where Song settings' **Cutoff curves** is at 8 bits - every origin's but SIDbase's and SidFactory2's - the chip gets only the top 8 of the 11. The filter's **Start** knob, a filter table and the `CTO` command are 8-bit too (see [Wider values](eightbit.md#wider-values)).

### Picking a curve

The curve's name at the right of the header opens a **gallery** beside the plot - on its left, over the plot, in a window too narrow for that - with the curve's **name** at its head. It holds every curve of that kind in the song as a small plot, **nearest to the open curve first**: the open one, then any that play *identically*, then the rest by how far they are. Each draws the open curve faintly behind it, its corner saying `identical` or how far off it is. Curves are compared by what they play frame by frame, loop and all, so a ramp drawn as two rows is identical to the same ramp drawn as one. Hover and click work as for waveform programs. While you hover, the view below shows the curve you hear fitted to itself; your zoom comes back with your curve.

The **x** in a plot's corner **deletes** that curve from the song, leaving every instrument playing it with none; the gallery stays open, and one undo step brings it all back. While a **Re-point** or **Vibrato curve** command jumps to a curve, its x is dimmed. **Clear** in the header removes the curve from this instrument only, leaving it in the gallery.

## Per-voice follow cursors

While the song plays, the open lane draws a **cursor for every voice currently sounding this instrument**, in the voice's colour, on the exact step it plays: the emulated player's own lane cursor, **frame-accurate**, not an estimate from the tick. The ADSR graph and the curve plot have them too. A moment after a voice's note has died away its cursors go: the player walks its programs on, unheard.

Beside a pulse or filter curve's plot, a thin **bar** shows the value the chip holds now: the pulse width of each voice playing the curve, in its colour, or the filter's cutoff. The bar is the whole range - `$000` to `$fff` for a pulse, `$000` to `$7ff` for a cutoff - however the plot is zoomed, a bracket on its edge marking the part the plot shows. On a held note, a loop whose rise and fall don't cancel is seen leaving the plot's view and wrapping round at the end of the range (see [Wrapping round](eightbit.md#wrapping-round)).

A program that **runs out** rather than looping stops where it ends, and its last step's value goes on sounding; its cursor is drawn **dimmed, holding on the step it stopped on**. A voice not running the program draws no cursor.

A **pitch or waveform** program whose steps from some point on all hold one value is stopped there by the player too, but its cursor goes on through the steps as written, at the lane's speed and round its loop. Under the **Instruments** multispeed it holds, dimmed, where the player stopped.

## Frames view: the lanes frame by frame

The **Frames view** button on the toolbar shows the selected instrument's lanes side by side, **a row per frame**, so you see which values sound together.

The frames are the instrument's own note as the song would play it, from frame **0**, the note's first, at the top, to the end of its release. A column per lane:

- **Waveform**, **Pulse** and **Cutoff** - what the chip was given on that frame, in hex, the cutoff in its 11 bits as the filter curve reads it.
- **Filter** - the pass band and resonance, as the curve's row list writes them: `LB5` is low and band pass at resonance 5, `-0` none open.
- **Pitch** and **Arp** - the step each program plays: its offset in semitones, or a fixed step's note.

A value is printed on the frame it **changes** and left blank while it **holds**. Past the last frame where anything changes - most often in a release the lanes have stopped moving in - the frames are **folded into one row**, such as `3-40 holds: the release`. The filter's columns are dimmed where this voice does not go through the filter. Every other frame is shaded, a line marks where each tick starts, and the frame the gate falls on is marked in red. **Hover** a row for every lane's value on that frame, held ones included.

**It follows the lanes.** The open lane's column is lit - Cutoff and Filter both for the filter lane, none for the vibrato, which has no column here. **Hover a step** in the lane view - a table's step, or a curve's row in the strip under its plot or in its row list - and the frames that play it light up here; on a curve's plot, the frames that play that one frame of the curve. **Hover a frame** here and the lane view shows the step it plays: a head on the table's step, or on the curve at that frame, its row lit below. A pitch or waveform step keeps its own frames even where it is the same as the step beside it, which the chip cannot tell apart. The Frames view only shows the lanes; you edit them in the lane view.

It shows the player's own timing. Frame 0 sets the waveform and the envelope and nothing else, so the pitch and the pulse start on frame 1 - the first step the lane view draws is the one frame 1 plays. Where the song's origin calls for it, the pulse holds still on the frame a voice reads its next note, that frame playing the pulse step before it. And where the song's **Cutoff seed** is *Publish the head* (a CensorEd song's is), the **Start** sounds a frame before the program's first row runs, on a frame no row plays, so hovering it lights nothing in the lane view.

The note, its length and the voice are set on the **Signal path** strip.

## The piano keys along the bottom

While the instrument editor is open in the DAW view, the band along the foot of the window shows a piano instead of the output wave: every note the chip can play, C-0 to A-7, the notes the voices are sounding lit in their colours, whatever plays them. The keys play the selected instrument, and a drag across them glides. Mouse and computer keys go the same path, so they chord together on the armed voices.

The **letters** on the keys are your computer's keys at the entry octave - `Q` to `P` along the top row, `Z` to `M` an octave below - the bar over them showing which octave that is; `F5` / `F6`, or the **Oct** box, move it.

Left of the keys, two strips:

- **bend** - the pitch bend, up to the range set in **Preferences > MIDI** either way, springing back when you let go; a MIDI pitch wheel moves it too. A take records the wheel's bends as bend dots on its notes ([Pitch bends](clips.md#pitch-bends)); the strip's own drags are heard only.
- **mod** - the **vibrato stick**, while nothing is learned onto your MIDI mod wheel (CC 1). With the wheel up off its rest, or the strip held, the notes you play take the toolbar's **Vib**: the note you are holding at once, and each note you start while it is up. It is a switch, not a depth: a little way up is all of **Vib**. Back at rest, the notes return to the instrument's own vibrato, the wobble stopping mid-swing, so a long note can end a little off its pitch until the next one. A take writes it into the clip: a Vibrato command where the stick went up under a note and on each note started while it was up, and the return to the instrument's own vibrato where it came down. It is heard while stopped, while recording, and while the song plays on a voice with its **R** on or with your keys on a voice that has no clips of its own - not in plain playback; on a song under the fused glide rule whose glides leave no room for a Vibrato, it does nothing and a take records none. To put a Vibrato or Envelope knob on the wheel instead, right-click the knob, pick **Learn MIDI** and move the wheel; the strip then shows that knob's value and turns it as the wheel does. With this page closed, the wheel turns that knob of the toolbar's **Instr** instead, the instrument your keys play.

## Pulse, filter and vibrato

In the columns left of **LANES**, the instrument-level parameters.

### Pulse

A **Sweep / Curve** source, a **PW** range knob - a start pointer, and a ring for the minimum and maximum the sweep travels between - a **Rate** knob and an **Up / Down** direction.

**Sweep** is a generator: its knobs write the instrument's **Pulse** curve, redrawn in the Pulse tab as you turn. **Curve** is the pulse lane as you drew it, the sweep knobs dimmed. Switching to Sweep leaves a drawn curve playing until a knob moves, and **Curve** on a slot with no curve starts one to draw on. Drawing on a sweep's curve, or picking another curve for the slot, switches the instrument to Curve. There is no pulse table: the player plays a pulse program as a curve.

**Start** is live in every mode, since every pulse program begins from it: outside Sweep it has a knob of its own beside the dimmed range.

A setting that would generate a curve too long for the player to hold leaves the knob where it was, with a **Not applied** line under the knobs giving the reason.

### Filter

The same shape - **Sweep / Table / Curve**, a **Cutoff** range knob, a **Rate** and **Up / Down** - plus a **Reverse / Latch** type for what the sweep does at its bound. Sweep writes the instrument's **Filter** curve as the pulse's does. **Start** is where a sweep or a curve that opens on a ramp begins; a table, or a curve that opens on a jump, has its own first value, and the knob dims. Choosing **Table** or **Curve** on a slot holding the other kind, or nothing, starts a new one of that kind, leaving the one it replaces as it was.

**Routing** - the **V1 V2 V3** above a filter program - sets which voices the program sends through the filter, under the filter rule *Any voice, routing per program*, a SIDbase or GoatTracker song's (Song settings has the rule). It is part of the program's **filter control**, with the pass band and resonance, so a new filter program starts with one - low pass, resonance 0, routed to V1. A table edits its filter control per step under the grid; a curve's is added and removed beside V1 V2 V3, and set under them for the whole program: **Pass band** - **Low**, **Band**, **High**, any of them together - and **Resonance**, 0 to F. Where the program's rows differ, as an imported one's can, a button is half lit and the resonance reads **mixed**; setting one sets it on every row and leaves the rest of each row as it was. A control added back after it was removed starts at low pass, resonance 0. Without a filter control, or under another filter rule, **V1 V2 V3** are dimmed, as are a curve's pass band and resonance without one.

Under the knobs, the **response** draws what the filter does to each frequency at this instrument's setting - its **Start** as the cutoff, with the pass band and resonance the program sets first, or the song's own where the program sets none - with a line at the cutoff and its frequency; 0 dB is the level the pass band lets through. While the instrument plays through the filter, from a key or the song, it draws what the chip is set to as it plays, marked **live** in its corner. It is the song's own chip model's: the 6581 and the 8580 put the same cutoff value at very different frequencies. Each resonance is measured the first time it is drawn, which takes a moment.

A filter program can also change its pass band and resonance partway through, as a tracker's filter table does with a set row. **Right-click** a dot on the curve for **Filter from row N**: the pass band and resonance from that row until the program's control next changes; it stays open while you set them. The row table's **filter** column shows each change on the row where it starts - `L 0` is low pass at resonance 0, `BH A` band and high pass at A. A stretch set back to the control before it joins it again. On the plot each stretch is tinted by its pass band - blue for low, green for band, red for high, their mixtures where more than one is open - with the track headers' pass band icon and its resonance by the dot where it starts.

**SID quirk:**

There is **one filter** on the chip, shared by all three voices, so one source drives its cutoff. Under CensorEd's filter rule that is one voice, tagged **FLV** in the DAW view's track header, picked in Song settings and fixed for the tune; with it set to the global automation lane, no voice's own sweep can take the filter back. Under the other rules - a SIDbase song's among them - whichever voice last started a filter program drives it.

An instrument on that voice with **no filter program leaves the cutoff alone**, and whatever program is running keeps running, so one instrument's sweep goes on through the notes after it until another instrument with a filter program of its own takes over, as in GoatTracker and SID-Wizard.

The 6581's filter changes with **how loud** the sound going through it is, most at its lowest cutoffs, where a voice at full volume opens it by an octave and more. So on a 6581 the response is tagged **6581, approximate**: it's the filter's answer to a voice at about a third of full volume.

### Vibrato

The strip at the top picks where the instrument's vibrato comes from: **Vibrato**, **Curve** or **Generator**.

**Vibrato** is the vibrato with knobs that GoatTracker and SidFactory2 songs import to:

- **Rate** - one leg of the wobble in frames, 2-127; a whole period is two legs, and the readout shows the period.
- **Depth** - its width. With **Depth follows the note** on it is a fraction of a semitone, equally wide in every octave (0-127, 127 almost two semitones a frame); off, a fixed amount added to the frequency each frame (0-255), wider in cents the lower the note, so the readout gives its width at A-4. Switching keeps the width at A-4 as near as the new form can.
- **Delay** - frames from the note's start to the vibrato's, 0-127.

The readout under the knobs gives the period in frames and the swing, peak to peak, in cents. The `VIB` command sets these values on a sounding note without restarting the wobble, and Song settings -> Vibrato centring decides whether an odd Rate swings evenly about the note.

**Curve** is a vibrato drawn by hand in the Vibrato tab. **Generator** writes that curve from four knobs, redrawing it in the Vibrato tab as you turn:

- **Rate**, **Depth** and **Delay** - the Vibrato's, with Depth a fixed amount added to the frequency, since a curve cannot follow the note; the readout gives its width at A-4. With no Ramp the curve plays exactly what the Vibrato plays with the same knobs and Depth follows the note off.
- **Ramp** - what the Vibrato cannot do: the frames it takes to reach full depth. The wobble grows from nothing at the Rate and then holds, the curve ending in one full period that repeats for as long as the note sounds.

The first time you pick Generator, its knobs start where a new Vibrato does, read at A-4 - Rate 8 and a depth 50 cents wide there, with the instrument's Delay - and write their curve if the slot has none. After that, switching between Curve and Generator leaves the curve alone until a knob moves. Drawing on the curve, or picking another one for the slot, switches the instrument to Curve. The Vibrato plays instead of the curve, which is kept for when you switch back. A new instrument has no vibrato, so it costs the song nothing.

A long Ramp on a fast Rate takes many rows, and a song's vibrato curves share 255 bytes: a setting that would need more isn't applied, and the panel warns you why.

A CensorEd song's vibratos arrive as curves, exactly as its own player played them.

**Glide** is the instrument's default portamento rate and belongs to none of the three.

## Speed table

The song's slide rates, one table for all its instruments. An entry is used, by its number, by:

- an `FX.` portamento or tone portamento: the entry its p2 points at ([FX. Effect](commands.md#fx-effect-rpt-re-point-frt-filter-route));
- a glide `Shift`+`G` gives a note whose instrument has no **Glide**, and a glide whose dot was dragged to a fast rate.

Those glides add their entries themselves, and an imported song brings its slides' rates. Slides can share an entry, so an edit changes every slide that uses it; the row shows how many do.

A vibrato uses none: `VIB` and the instrument's **Vibrato** hold their own values.

An entry is a 16-bit rate, high byte first: how far the frequency moves each frame ([Wider values](eightbit.md#wider-values)). With a first byte of `$80` or more it follows the note instead: the gap from the note to the semitone above, halved as many times as the second byte says.

The panel adds and edits entries but takes none out: **Clean** on the [Capacity](caps.md#unused) page takes out those nothing uses.
