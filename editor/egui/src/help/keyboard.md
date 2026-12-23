# Keyboard

The keys as SIDbase ships them, by view. None fires while a text field holds the keyboard, so
`Ctrl + Z` in a rename undoes the typing, not the song.

**Preferences > Keys** lists every key and changes any but `Ctrl + C`, `Ctrl + X` and
`Ctrl + V` - click a row's **Listen** dot, then press the key to add - and binds any to MIDI
too (the [Keys](input.md) page).

## Everywhere

| key | action |
|-----|--------|
| F12 | open / close the help window |
| Shift + F12 | help lens on / off |
| Space, F2 | play / pause |
| F1 | play from the top |
| F3 | play a clip round and round: the one open in the clip editor, else those picked on the timeline, else the one under the playhead on the voice of the clip last clicked; in Tracker, the one under the cursor |
| Shift + F3 | play the record range round and round, as F3 plays a clip |
| Esc | in a text field, leave the field and nothing else; while dragging clips, give the drag up and put them back; otherwise close Preferences or the open tab (song settings, clip editor, instrument, live clips), leave a maximised scope, drop a selection |
| F5 / F6 | entry octave down / up |
| F7 / F8 | default instrument down / up |
| F9 | flash the DAW clips that play the open instrument |
| F11 | full screen on / off |
| Shift + F11 | fill the window with what you last clicked in, the timeline or the pane under it (DAW view); with the clip editor's command lane last clicked, give the lane the clip editor's room |
| Ctrl + Z | undo |
| Ctrl + Shift + Z, Ctrl + Y | redo |
| Ctrl + B | flip: back to the step you were on before, and again to come back |
| Ctrl + Alt + Z | open / close the history window |
| Ctrl + P | open / close [Preferences](preferences.md) |
| Ctrl + N / O / S | new project / open / save |
| Ctrl + Shift + S | save as |
| Ctrl + 1 ... Ctrl + 9, Ctrl + 0 | show the page stored on that key |
| Numpad 1 ... Numpad 9, Numpad 0 | the same as Ctrl with that digit |
| Ctrl + Shift + P | the shortcuts page: store the window's layout on a key, or empty one |
| Alt + Left / Alt + Right | back / forward through the pages visited |

**Pages.** A page is the window's layout - Tracker or DAW, the tab under the timeline, the scopes,
signal path and frames, a maximised scope, the open automation rows, where the instrument
editor's panels are and which are folded, the lane open in LANES, the timeline's row height, and the
fill - stored on one of ten keys, `Ctrl + 1` to `Ctrl + 9` and `Ctrl + 0`. The numpad's digits
press them on their own, NumLock on or off: off, they are still page keys, not arrows, Home,
End, Page Up / Down and Insert. The digits along the top of the keyboard stay note keys, and
Tracker's.
A key brings its page back as stored, whatever has changed since; pressed again on its
own page, it puts back what changed there. Three come stored: 1 the instrument editor with its
signal path, 2 the clip editor, 3 live clips. To store one, set up the screen, open the shortcuts
page - **View > Shortcuts page...**, or `Ctrl + Shift + P` - and click a key in it. The editor
first opens on the timeline with no tab, which is none of them, and after that as you last left
it. `Alt + Left` and `Alt + Right` go back and forward through the pages visited, each as you
left it, the view the editor opened on included. The **View** menu has the stored pages too, and
Back and Forward; **View > Restore default pages** puts the three back as they ship, leaving what
you stored on the other keys. The pages are kept between runs, with the window's size, **Snap**
and the sizes of the scope column, the output wave and Tracker's table, in `sidbase/editor.txt` in
your config folder.

Space and F2 play from the playhead - the cursor row in Tracker - as **Play** does; the
transport's clip buttons and `Ctrl + Left` / `Ctrl + Right` take it to a clip's start or end.
F3 plays its clip from start to end and round again, the other voices playing what they play
there, until a pause, a stop or a jump of the playhead; the locators stay as they are, and
**Record** goes off. Each **Stop** goes back a step: a pause, then the locator start point, then the
song's start, which also restores the song's default tempo, so an accidental `TMP 00` is not a
dead end (see [Transport](toolbar.md#transport) on the Toolbar page).

The **Oct** and **Instr** boxes on the toolbar are the entry octave and default
instrument. The **V1 / V2 / V3** readout beside them is the instrument each voice is sounding
now; the instrument list marks it with a dot per voice, in that voice's scope colour.

## Play-along (DAW view)

| key | action |
|-----|--------|
| F4 | arm / disarm the focused voice for keyboard monitoring |
| Shift + 1 / 2 / 3 | arm / disarm that voice |
| a click on a voice's track header | arm that voice alone |
| Shift + click on a voice's track header | arm / disarm that voice, the others left as they are |
| L / R / M / S | [legato, record-arm, mute and solo](daw.md#the-three-voice-tracks) for every play-along voice at once - once their note key section is switched off (below) |
| the piano keys below | sound the entry octave and instrument on the armed voices |
| the piano drawn along the instrument editor | the same, by mouse: click a key, drag to glide; its letters are these keys |

The **play-along voices** are the ones your keys play on, lit in their track headers: the R
voices while any **R** is on, whatever is armed, and the armed voices otherwise. **L**, **R**,
**M** and **S** switch their feature on for all of them, or off where all have it already. As
they ship they are note keys - M and S in **Note keys, Oct - 1**, L and R in
**Note keys, Oct** - so each acts only once its note key section is switched off in
**Preferences > Keys**, as a MIDI keyboard's player would have it.

With more than one voice armed, held keys spread one per voice - a chord. With one armed it is
monophonic, last-note priority, and with that voice's **L** on a key played over a held one ties
to it rather than starting again. The keys play along with the clip editor open too: opening a
clip arms its voice alone and closing the clip editor gives back the arming you had, so chords
across voices want it closed.

While the song plays, a key holds its note as it does when stopped on a voice with no clips of
its own, and sounds whatever instrument it plays, even one no note in the song uses.

## MIDI

The editor listens to every MIDI input it finds when it starts, except one turned off in
**Preferences > MIDI** (below). A MIDI keyboard's keys play along like the piano keys, on the armed voices
with the **Instr** instrument, in both views. **Oct** transposes them: at 4, middle
C plays C-4. While the clip editor shows
a transposed clip, every key played along - computer, MIDI or a click on the keyboard - sounds
moved by the clip's transpose, as the clip's own notes are. The **pitch wheel** bends the notes
your MIDI keys play, by up to the range set in **Preferences > MIDI**. A take records the wheel's
bends as bend dots on its notes ([Pitch bends](clips.md#pitch-bends)); without a take, a bend is heard in the preview only and reaches neither the
song nor an exported `.sid`.

**Right-click** a control for **Learn MIDI**, then move a knob, fader or wheel; **Forget MIDI**
in the same menu unbinds it. The **Envelope** knobs (Attack, Decay, Sustain, Release), the
**Vibrato** knobs (Rate, Depth, Delay) and the **Oct** and **Instr** boxes learn one this way,
over their whole range. An Envelope or Vibrato knob turns the instrument the **Instrument** tab
shows while it is open, else the toolbar's **Instr**: the one your keys play along the timeline
and in a take. **Oct** and **Instr** also offer a step (**octave up / down**,
**next / previous instrument**), which a key or a button learns; a key bound to a step no longer
plays. A key or a button learned the same way onto a voice's **L** in the timeline header
switches its legato, onto its **R** record-arms and disarms the voice, and onto one of the
transport's eight buttons does what a click on it does; every row of **Preferences > Keys** learns
one too, through its **Listen**. A controller that sends MIDI's own Start, Continue and Stop needs
nothing learned: Start plays from the song's start, Continue plays on, and Stop pauses where the
song is (see [Transport](toolbar.md#transport) on the Toolbar page). While a control waits to learn, `Esc` or the **x** on the
amber callout beside it stops the wait (the callout appears at the toolbar's *MIDI learn* note
while the control is out of sight). Picking an instrument by MIDI opens it too, so the Envelope
and Vibrato knobs a controller turns next are the ones shown. A controller's turns are one
undo step, recorded once it has been still for half a second.

**Each controller has its own bindings.** A binding belongs to the controller moved while
learning it; the same knob or key on another does nothing until learned there too, so one
controller's knob can turn **Oct** while another's keys play. A control can be bound on several
controllers at once; its menu lists each with the controller's name and its own **Forget MIDI**.
Bindings made before controllers had their own work on every controller until forgotten.

**Preferences > MIDI** has each controller's settings and bindings (the [MIDI](midi.md)
page).

## The Tracker pattern editor

Note keys go by keyboard *position* (a QWERTY piano): two rows, a piano an octave apart. The
upper row starts at the current octave, the lower one an octave below; each reaches an octave up
at its right end.

```
upper (octave O):   Q 2 W 3 E R 5 T 6 Y 7 U  I 9 O 0 P
                    C C#D D#E F F#G G#A A#B  C C#D D#E   (O+1)

lower (octave O-1): Z S X D C V G B H N J M  , L . ; /
                    C C#D D#E F F#G G#A A#B  C C#D D#E   (O)
```

A note entered plays on the voice you are editing for as long as you hold the key.

### Moving

| key | action |
|-----|--------|
| Up / Down | move the cursor row |
| Left / Right | move between columns: note - instrument - cmd type - p1 - p2, wrapping past either end of a track into the next voice's columns. With **AUTOMATION** on, the voice's lane - type, p1, p2 - comes after the p2, and the global lane's after voice 3 |
| Tab / Shift + Tab | the same as Right / Left: after a command, Tab goes on to its value |
| Page Up / Page Down | move the cursor 4 rows |
| Home / End | the cursor to the clip start / end |
| Shift + Home / End | the cursor to the song start / end |

### Notes (note column)

| key | action |
|-----|--------|
| the piano keys above | enter a note at the current octave |
| `-` | gate off (`---`) |
| `+` | gate on (`+++`) |
| Shift + T | toggle **tie** on the note (yellow superscript) |
| Shift + G | toggle **glide** on the note |
| Shift + T / G with a selection | set the flag on every note in the block, or clear it if all have it already |
| Backspace | clear the note cell |

### Instrument (instrument column)

| key | action |
|-----|--------|
| `0`-`9`, `A`-`F` | set this note's instrument (one hex digit) |
| `+` / `-` | the next / previous instrument the song has |

### Commands (command columns)

| key | action |
|-----|--------|
| `0`-`F` in the type cell | the opcode in hex: one digit (`E` = `VIB`), but two for `ARP`, `1` then `0`, and for `NST`, `1` then `1`; `0` removes the command |
| `+` / `-` in the type cell | the next / previous command the list beside it offers; `-` from the first removes the command |
| `0`-`F` in p1 / p2 | a hex parameter (rolls in two digits) |
| `+` / `-` in p1 / p2 | the parameter one up / down, skipping values the song can't play |
| Backspace | clear the command |

On the type cell the command reads as hex, with a list of every opcode beside it - code,
mnemonic and name, the current one marked; click one to put it on the step. Off the cell it
reads as the mnemonic. What each one does is on the [Commands](commands.md) page.

The automation lanes' columns take the same keys, and Backspace removes the event. The list
beside a lane's type cell has only what that lane takes, and a code it does not take is refused.
Selections, and inserting and deleting rows, act on the clips' columns only.

### Selection and rows

| key | action |
|-----|--------|
| Shift + arrows | extend a selection block |
| Ctrl + C / X / V | copy / cut / paste the block |
| Backspace | clear the selected block (or the cursor cell) |
| Insert / Delete | insert / delete a row in the current lane (ripple) |
| Shift + Insert / Delete | insert / delete a row across both lanes |
| Esc | drop the selection |

## The clip editor (piano roll)

| key | action |
|-----|--------|
| Up / Down | move the selection one semitone |
| Shift + Up / Down | move the selection one octave |
| Left / Right | select the note before / after the selection; with nothing selected, before / after the cell last clicked |
| Shift + Left / Right | select a note more or fewer, from the note where you began, as a block grows and shrinks in Tracker |
| Alt + Shift + Left / Right | move the selection one step earlier / later, while every note stays in the clip |
| Delete / Backspace | delete the selection |
| Ctrl + A | select every note of the clip |
| Ctrl + C / X / V | copy / cut / paste the selection; a paste puts its first note on the cell last clicked, outlined |
| Ctrl + D | copy the selected notes after them, on the next beat they reach; the copies are selected, so pressing again goes on |
| Shift + Q | put the selected notes back on their steps (**Quantize**): a note recorded late, with Song settings' **Quantize** off, loses its delay |
| Ctrl + Left / Right | the playhead to the clip's start / end, and from there to the start of the clip before / after, as the transport's clip buttons do |
| Ctrl + Up / Down | the playhead to the locator start point / the locator end point |
| Ctrl + Enter | open the clip at the playhead on this clip's voice, at the clip editor's zoom, the clip in the middle; the keys stay here |
| Alt + Up / Down | the clip on the voice above / below that plays the most of what is in view, the view holding still; a voice playing nothing in view is passed over |
| Alt + Z | zoom in on the selected notes, across and down; again, the zoom from before |
| Esc | close the clip editor |

## The instrument editor

After a click in the instrument editor, until a click on the timeline or a clip, these keys work
on the **open instrument**:

| key | action |
|-----|--------|
| Up / Down | open the instrument above / below; the keys play it next |
| Ctrl + C | copy the open instrument - onto the system clipboard too, as the text of a `.sidins` file |
| Ctrl + V | paste the instrument on the system clipboard over the open one |
| Delete / Backspace | remove the dots picked on a curve |

Typing in a box over a lane's steps, or in a number of a curve's rows, `Tab` and `Left` / `Right`
put the value in and go on to the next / the one before - the arrows from the start / the end of
what you typed, or while the number is still picked whole - and in a curve's rows `Up` / `Down`
go to the row above / below.

The copy is plain text: it pastes into a chat or a text file, and an instrument someone posted
there can be copied and pasted back with `Ctrl + V`. A copied set of several opens the list to
pick from, as loading a file of several does.

## The DAW timeline

With the last click on the timeline (or no clip editor open and the last click not in the
instrument editor), these keys work on the **selected clips** and the **paste place** - the blue
I-beam where you last clicked in a voice's lane:

| key | action |
|-----|--------|
| Ctrl + C / X | copy / cut the selected clips |
| Ctrl + V | paste them at the paste place (at the playhead before any click); the place moves to their end |
| Delete / Backspace | delete the selected clips without copying them |
| Ctrl + D | a copy of the selected clips straight after them, each on its own voice, as the clip menu's **Copy after it**; the copies are selected, so pressing again goes on |
| Ctrl + Shift + D | the same as a **linked copy**, as **Linked copy after it** |
| Ctrl + A | select every clip |
| Left / Right | the previous / next clip on the place's voice |
| Up / Down | the voice above / below: the clip there, or the empty spot |
| Shift + arrows | the same, adding each clip to the selection |
| Ctrl + Left / Right | the playhead to the start of the clip before / after it on the place's voice - Left to the start of the clip it is in first - as the transport's clip buttons do |
| Ctrl + Up / Down | the playhead to the locator start point / the locator end point |
| Ctrl + Enter | open the clip at the playhead on the place's voice in the clip editor, the keys staying here; a clip editor already showing a clip keeps its zoom, the new clip in the middle |
| Enter | open the selected clip in the clip editor - of several, the one selected first; after a take, the clip recorded last |

The Ctrl arrows leave the selection as it is; with the song playing, it plays on from the new
place. Playing, a Ctrl + Left goes past a clip's start the song left less than a beat ago, and
pressed again straight after one, it goes on back from where that one went, so a few presses walk
back through the clips. With `Ctrl + Enter` between them, the keys stay with the timeline, so the
arrows walk on to the next clip to open.

A pasted clip plays the same pattern as the one it came from, so it is a **linked copy**, as an
`Alt`-dragged one is: edit the notes of either and both change. Grow one past either end of its
pattern and it goes its own way from there.

The two zoom keys change the **view**, not the song, so they need no click in the timeline first
and work wherever you were last typing, while the timeline is open.

| key | action |
|-----|--------|
| F | fit the whole song across; again for the zoom from before |
| Shift + F | let the rows fill the room; again for the height from before |

## Undo

Every pattern edit is an undo step - one per typed note, instrument digit, command digit or
cleared cell - and a block operation (delete, paste, tie/glide over a selection, row
insert/delete) is one step. The last 256 steps are kept.

In the clip editor, an undo selects what was selected when its step was made - notes deleted come
back selected - and a redo what the step left selected, such as the notes a paste put down.

**The history window** (Edit > History, `Ctrl + Alt + Z`) lists them by what each did, the
current one lit. Click a step to hear the song as it was after it, playing on from where it is;
the steps after it are dimmed and stay until you edit, which drops them, as an edit after
`Ctrl + Z` does. It is a window of its own, where `Ctrl + Z`,
`Ctrl + B` and `Space` work as they do here, and `Esc` closes it.

**`Ctrl + B` flips** back to the step you were on before your last undo, redo, edit or click in
the history, and again to come back: change a knob, then `Ctrl + B` for before and after while
the song plays.
