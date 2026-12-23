# The Tracker view

**Editor mode** turns the timeline into a tracker: an order list down the left, three note columns across, hex everywhere. The same song: the same bytes, drawn the other way.

## Why have both views

Across the editor, **the underlying data is the same**: patterns, instruments, lanes and commands are the truth and a view is a skin over them, so two views editing the same bytes cannot drift apart.

- **Coming from a DAW**, the Tracker view is a live legend: a note drawn in the piano roll is `C-4 11` on a numbered row, and a groove set in the DAW is the `SWG` command it became - what a SID tune is made of.

- **Coming from a tracker**, this gives you a good way to see what the DAW view's operations look like in the Tracker view.

Some data is not yet represented in full in the Tracker view.

## Reading the layout

### The order list, left

One row per clip boundary, a column per voice for the pattern that voice is on from there, and a name column.

While playing, the list is centred on the **lead** voice - the one furthest through the song - with a marker riding each voice's current block. A voice whose pattern loops early takes its marker back up the list while the others carry on.

### The voice columns, right

One per voice, each with its own hex step counter, since the voices diverge. Five columns each, and an empty cell in any of them reads as dots:

| Column | Holds |
|---|---|
| **note** | A note such as `C-4`, `A#2`; `---` a gate off; `+++` a gate on, which takes hold of the note again with no new note (the clip editor's **gate on**). A `+++` acts only where the gate is down - after a gate off, before the next note: on a step where the note is still held it changes nothing until a gate off goes before it. Tie and glide show as a yellow superscript, and so does a note delay: a digit, the frames the note sounds after its row's start (a recording with **Quantize** off writes them). A note a gate off ends - the next thing in its column is the `---`, in this clip or the next - has a thin line beside it down to the `---`, and so does a gate on; a note the next note ends has none. |
| **instrument** | Two hex digits selecting the instrument for that note. |
| **cmd type** | The three-letter opcode - `TMP`, `SWG`, `ADS` and so on. Under the cursor it reads as the opcode's hex code, with the list of all of them beside it: a click on one puts it on the step, as typing its code does - starting on the values this song gives a new one - and `00` removes the command. One that would compete with what already runs on the step is dimmed, and its hover shows what it would compete with. |
| **p1 / p2** | The command's parameters, in hex. |

What each opcode does is on the [Commands](commands.md) page.

### The automation lanes

**AUTOMATION**, in the top right corner, shows the automation lanes - the timeline's **Auto** and **Global** rows - as columns: each voice's lane, **LANE**, after its command, and the song's global lane, **GLOBAL**, after voice 3. A lane holds one event a tick, so a cell is that row's event: its command, in the voice's colour or, on the global lane, the accent, and its two numbers. A lane belongs to the song, not to a clip, so its cells are on every row, between clips too. **GLOBAL** scrolls with the voice furthest through the song, as the order list does.

A lane's columns are typed into as the command's are - see [The Tracker pattern editor](keyboard.md#the-tracker-pattern-editor). The list beside a lane's type cell has only what that lane takes:

- a voice's lane: **MRK**, **ADS**, **CTO**, **AD.**, **SR.**, **FX.**, **RPT**, **VIB**, **ARP** and **NST**
- the global lane: **TMP**, **VOL**, **FLT**, **SWG** and **CTO**

**AUTOMATION** comes on by itself with a song that has events on its lanes.

**The cursor is the playhead:** one focus row, about 40% down the view, with the music scrolling past it. Navigation and editing share it, so the Tracker view needs no follow toggle - see [Tracker follow](follow.md#tracker-follow).

### The scopes, on top of each voice

Each voice's oscilloscope heads its column, above the notes that made it, and the whole song's output wave runs in one band across the bottom. The **OSC / WAVE / ENV / FFT** switch above them sets all three; ENV also prints each voice's live envelope level in hex. Clicking a scope mutes its voice.

### The table view, right

The four shared tables the player walks, in hex. **INSTRUMENTS** in the top right corner shows and hides them.

| Column | Holds |
|---|---|
| **Wave** | The waveform and pitch programs, which the player walks as one table: each row's waveform byte, or a delay, with its note beside it. |
| **Pulse** | The pulse-width program. |
| **Filter** | The cutoff program, its filter control in its own rows. |
| **Vib** | The vibrato curve. |

**The row numbers are absolute, and that is the point.** Every instrument's program is placed in the same *shared* table, one after another, and a row number here is the address the player uses. No other view speaks that coordinate: the instrument editor numbers each program from its own row 0.

A red `0c:7f>0b` row is a **jump**: `$7f` ends a program and the byte after it is the row the walk resumes at, which is how a program loops. A jump spends **two** bytes, drawn as one row, so the row numbers skip: `0c` is followed by `0e`. The destination is the jump's operand, not a step: the player never stops on it.

Rows are **tinted in a voice's colour** where they belong to the instrument that voice is on *at the cursor*, stopped or running. A band ends **on** the program's `$7f`, or on the single `$00` row a program that settles parks on instead of looping.

A **vibrato curve command** (`VBC`) belongs to no instrument: it sends a voice into a curve placed on its own, tinted in the accent colour. Where the command in force at the cursor *aims* is marked on the row's right edge in the voice's colour - the left-edge bar is where the walk **is**, the right-edge one where a command **points**. While the song plays, a brighter bar in the left gutter is the voice's live position; a voice with no program in a table is parked, and has no bar.

The view is read-only, and shows the tables *as packed*: what the preview player walks, not a redrawing of it.

The column's left edge drags. It opens wide enough for all four tables; narrowed, `+N more, drag wider` at its foot counts the ones left out.

## Note entry

The keys for entering notes, moving and editing blocks are under [The Tracker pattern editor](keyboard.md#the-tracker-pattern-editor) on the Keyboard page, and what one undo step takes back under [Undo](keyboard.md#undo).

The **Oct** and **Instr** boxes on the toolbar hold the octave and instrument new notes take.

`-` and `+` are the keys that type them, wherever your keyboard has them: on a Swedish keyboard `-` is the key right of `.`, where a US keyboard has the piano's top E, and here it puts a gate off. The piano's own signs - `,` `.` `;` `/` - stay in their places on any keyboard, and **Preferences > Keys** shows each key as your keyboard prints it.

A note is tied *or* gliding, never both - the player tests the tie first, so a glide on a tied note would never run - and setting one clears the other.

## Switching between views

**Editor mode** on the toolbar switches, keeping the position: Tracker's arrow and page keys move the same playhead the DAW ruler scrubs. Leaving Tracker stops a note-entry audition still sounding.

The help window follows context: with the Tracker cursor on a command column it shows the [Commands](commands.md) page.
