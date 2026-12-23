# The clip editor

Double-click a clip in the timeline to open it as a piano roll in the middle panel, with the clip's command lane under the notes.

## The keyboard

The piano down the left runs from C-0 to A#-7, every note a clip can hold. A black key is its own row, the white keys share the rows between them, and each key's middle is on its own row; a bar at the edge marks the pointer's row.

The keys your computer keyboard plays are drawn lighter, each printed with the key that plays it; **Oct** (and `F5`/`F6`) moves them, as on the instrument editor's keyboard. A drag across the keys moves the note. Double-click a key to pick every note of the clip on its row.

Keys light in the voice's colour as notes sound - the song's while it plays, yours as you play along, paused or stopped too - but only for the clip's own voice, on the row its notes are drawn on: for a transposed clip, the row whose note sounds what you hear.

**Playing along.** Opening a clip arms only its voice for play-along, so your keys (QWERTY or MIDI) play on the voice you are writing for, one note at a time. Closing the clip editor gives back the arming you had - close it for chords across voices - unless you changed the arming while it was open.

A **transposed** clip transposes what you play as it does its notes: transposed +2, the key on the C-4 row sounds D-4, so you play in the clip's key. What you record goes on the row you played.

## The toolbar

The toolbar across the top holds the clip's voice, number and name, the selected notes' instrument and the clip's **Transpose**, then the clip editor's own tools.

**Follow playback**, the crosshair, is the clip editor's own; the main toolbar's is the timeline's. While the song plays it opens each clip the playhead reaches on this voice (see [Follow playback in the clip editor](follow.md#follow-playback-in-the-clip-editor)).

**The drum view**, the three diamonds, draws every **percussive** instrument's notes as diamonds, each on its drum note's row - see [The drum view](clips.md#the-drum-view).

**Arp notes** and **shadow notes**, the next two buttons, draw what the clip's notes play beside their own pitch, and what the other voices play - see [Arp notes](clips.md#arp-notes) and [Shadow notes](clips.md#shadow-notes). One, the other or neither is on.

**The ear** sounds a note while you draw, press or drag it, and for a moment when the arrow keys move or select it; of several moved, the first sounds, at the pitch the move takes it to. A note you press, move or select sounds in its own instrument, one you draw in the toolbar's **Instr**, which it is drawn with. While one of your keys plays on the clip's voice, the ear leaves the voice to it.

The editor remembers how you leave all of these.

**Zoom to fit**: the two buttons beside the ear do for the clip what the two in the corner over the timeline's track headers do for the song. The first fits the whole clip across; the second fits its notes into the height and keeps them there as the room changes, until you zoom or scroll by hand. Each is lit while the view is the one it made; pressed again, it puts back the zoom you had. A page you store with the clip editor on it keeps which of the two are lit, and its key fits the clip as they were (**View > Shortcuts page...**).

None of these has a key to begin with: give one in **Preferences > Keys**, or right-click it to **Learn MIDI**.

**Zoom in on the notes selected**: `Alt`+`Z` fits the picked notes into the view with a step and a row of room around them, and again puts back the zoom you had; with nothing picked it does nothing. Its key is set in **Preferences > Keys**.

## The ruler

The ruler counts the song's bars and shows the locators: the span from the locator start point to the locator end point, brighter from the locator loop point on, green while the locators are on and a faint red while they are off. Its upper half is the locators', as on the timeline's ruler: drag a locator point to move it, drag the band between them to move all three, and double-click the band to switch the locators on or off. Its lower half moves the playhead. Right-click it to set a locator point there.

## Drawing and deleting

- **Double-click** empty grid to draw a note; hold the second click and drag right to draw it longer.

- `Shift`+**double-click** and hold the second click to draw freely: every step the pointer passes gets a one-step note at the pitch under the pointer. A quick move draws the steps it jumps over too, the pitch climbing or falling between them, and going back over a step draws it again. Snap to grid does not apply, and whatever was on those steps is drawn over. The stroke is one undo step; the ear sounds the pitch under the pointer.

- **Double-click** a note to open its instrument in the instrument editor and make it the instrument the keys play.

- `Ctrl`+`A` selects every note of the clip with their bend dots - in the drum view, every diamond.

New notes take the instrument in the **Instr** box on the toolbar.

## Selecting

`Shift`+click adds or removes a note, and a drag on empty grid selects with a band. **Select** on the [right-click menu](clips.md#the-right-click-menu) picks notes by instrument, pitch or place.

`Left` and `Right` select the note before or after the selection, as a click on it does, and scroll it into view. With nothing selected, they start from the cell last clicked.

`Shift`+`Left` and `Shift`+`Right` select a note more or fewer, from the note where you began, as a block grows and shrinks in Tracker.

With notes selected, the header shows their **instrument** beside the clip's name - *mixed* when they differ - and picking one there gives it to them all. The toolbar's **Instr**, which new notes and the play-along take, stays as it is.

Clicking the ruler to seek keeps the selection. **Double-click the ruler** to play from there, as on the timeline's.

## The right-click menu

Right-click a note for its menu. On a selected note it acts on the whole selection, and on any other note it selects that one.

- **Add command...** puts a command on each note's step, as one undo step. It replaces a command already there ([C01](errors.md#c01-slot-occupied)). A note where it would compete with something goes without, and the status bar will tell you how many took it ([C02](errors.md#c02-commands-compete)).
  - With **Keep what is there** lit, at the top of its list, a step with a command keeps it, and the new one goes on the voice's automation lane at that step, wherever the song plays it. **TMP**, **VOL**, **FLT** and **SWG** go on the global lane. A note whose lane has an event there already goes without.
- **Add velocity** gives each note without one a velocity, starting at what its instrument sustains at, as a double-click on the **Velocity** row does. Then every velocity of the notes is picked, so changing one in the gutter changes them all. A tied or gliding note takes none.
- **Arpeggio...** opens the list of arpeggios for the `ARP`s on those steps, and what you pick goes on all of them.
- **Remove commands** removes them from those steps. Pitch bends stay.
- **Remove velocities** gives the notes their instruments' own sustain back.
- **Tie**, **Glide** and their **Remove** entries work on each note that can take them.
- **Copy**, **Cut** and **Paste here** do what their keys do. A paste starts on the step and pitch you right-clicked.
- **Select** picks other notes: all of them, the ones not selected, those with the same instrument or pitch, those from where you right-clicked to the clip's end, or every note of one instrument. A note's instrument is the one its label shows.

On an empty spot in the grid, **Paste here** and **Select** are the whole menu.

Right-click an `ARP` on the command lane for the same list, at the pointer. It sets that `ARP`, or if it is one of several selected, all of them.

Right-click a `VIB` there for **Copy to Vib**, which gives its rate, depth and follow to the toolbar's **Vib**.

## Moving and transposing

### Nudging a selection

- `Up` / `Down` move the selection **one semitone**.

- `Shift`+`Up` / `Shift`+`Down` move it **one octave**.

- `Alt`+`Shift`+`Left` / `Alt`+`Shift`+`Right` move it **one step** earlier or later, while every note stays in the clip.

- **Dragging** a selected note moves the whole selection in pitch and time.

- Hold `Alt` while you drag to drop copies instead, bend dots and all, as `Alt`+drag does with clips on the timeline; the pointer shows a copy sign. The keys are set in the **Mouse** section of **Preferences > Keys** - `Ctrl`, say.

- `Ctrl`+`D` drops such copies after the selection: as far on as from its first note to where its last ends - a note with no end counting its one step - and on to the next beat, so a run comes back on its grid. The copies are selected, so pressing it again puts down the next; one that would land past the clip's end is left out.

A click in the note grid, on a note or empty space, outlines the **cell** under it, and a paste puts the first copied note on that cell's step and pitch, the rest keeping their distance from it. Before any click, a paste lands at the playhead's step at the notes' own pitches. A note that would land past the clip's end is left out. A pasted note replaces whatever is on its step, but its length stops at a note already in its way, which keeps its own.

### Transposing the whole clip

**Transpose** in the header shifts the whole clip by semitones. It is the clip's, not an edit to its notes - for a pattern reused a fourth up, say.

### Naming the clip

The header starts with the clip's voice and **number** - its number in the Tracker view's order list - then its name. A name goes to every clip playing the same pattern, and the timeline draws it after the number (`02: Verse`), so a named clip is still found by its number in Tracker.

## Resizing

Point at a note and each **end** shows a **grip**, a short line in the bar's first or last few pixels: drag it, anywhere up or down the bar's end, to lengthen or shorten the note. A note drawn too narrow for two grips has only the one at its end; zoom in to move its start. Grab a selected note and every selected note resizes from the same edge; grab another and only it changes.

## Learning the surface

The magnifying glass at the right end of the toolbar (or `Shift`+`F12`) turns on the help **lens** ([The help lens](toolbar.md#the-help-lens)): it labels everything near the pointer at once, so a sweep explains a whole region.

Here the lens also shows each thing as the **Tracker** view prints it: a card for a note, a gate off, a gate on, a command or a bend dot shows its row - its step, the note with a `T` riding it for a tie or a `G` for a glide, the instrument, the command and its two numbers - with that thing's part marked. An event on an automation lane names its column in Tracker, which shows the lanes with **AUTOMATION** on. A velocity has no column in Tracker; its card says where it lives.

## What a note has

A note's **velocity** and the **commands** on its steps are on the lane under the notes, each on its own row, in its step's column: **Velocity** for velocities, **CMD** for the clip's commands (see [The command lane](clips.md#the-command-lane)). A command that fires **part way along** a note sits at its own step, not the note's start.

A note's label reads its **note**, then its **instrument** by number and name - `C-2  03: Another Bass`. Where the bar is too short, the label runs on over the note's tail or release, stepping round the socket on its end.

A **gliding** note shows the instrument you will HEAR, in faint text: a glide does not re-trigger, so the previous note's sound goes on. The step still stores its own instrument, which Tracker shows.

**Only things you authored are drawn.** A step with nothing on a row takes the instrument's own values.

## Ties and glides

A note's **right end** has a **socket**, halfway up the bar, just in from the grip. Drag from it onto anywhere on the next note and that note is **tied**: its pitch with no new attack, the envelope and the instrument's programs running straight on. The same drag onto a tied note removes the tie, and so does letting it go over empty grid.

A slide into the next note is a **pitch bend** - see [Pitch bends](clips.md#pitch-bends).

A clip's **first note** has its socket at its **left end** instead, halfway up the bar, just in from the grip there: click it to tie the note to whatever sounds into the clip - a note held over from the clip before - and again to remove the tie. A clip edge is not an event; the music runs straight through it.

A tie is drawn **joined** to what it continues: out of the socket on the note before, across any gap, into the tied note's start, a dot at each end; a clip's first note has its tie come in from the left.

A note flagged as both a tie and a glide is a **tie**: the player takes the tie and the glide does nothing, so the roll draws a tie.

`Shift`+`T` ties each selected note to whatever sounds before it, a clip's first note included. `Shift`+`G` gives each a **glide** from the note before instead: a slide to the new pitch without re-triggering, at the instrument's own portamento rate where it has one, otherwise at a rate worked out to land by the end of the note. A glide is drawn as a bend line from the old pitch, a hollow dot where it arrives: drag the dot left or right to make the glide faster or slower ([Pitch bends](clips.md#pitch-bends)). The length you give one that way is remembered: `Shift`+`G` then gives each glide that many steps, up to the next note, whatever its instrument's rate. While one is remembered, the clip editor's title bar shows it after the selected notes' instrument; its **`x`** forgets it, and so does opening another song. A clip's first note glides from whatever sounds into the clip; only a note with nothing at all sounding before it - a voice's first note - is left out of `Shift`+`G`. As in the Tracker view, a mixed selection comes out uniform: the connection clears only when every note already has one.

A connection only means anything against the note just before, so that is the only note it can land on: the line turns **green** over the note it will connect to, **red** over one it cannot.

## Pitch bends

With **Pitch bends** on, at the clip editor's foot, every note shows its **bend line** - its pitch, step by step - struck through its bar:

- **Click** a bend line to put a **dot** on it, where the line already is, so nothing changes until you move it; the same press, held, drags it.
- **Drag** a dot to bend the line to it: sideways to another step, up and down in whole semitones, between them with `Shift` held. A slide can run from the bottom of the chip's frequency range to the top; a dot stops only where its pitch would leave it - from the highest notes, about a semitone up.
- **Double-click** a dot, or click the small **`x`** beside the one under the pointer, to remove it.
- **Click** a dot to pick it and **`Shift`+click** others to pick them with it, or drag a band from bare grid, which picks the notes it touches too. Picked dots are ringed white, and a drag of one moves them all, as far and as many semitones; `Up` and `Down` move them a semitone, `Delete` removes them.
- **A note takes its dots with it.** Picking a note, by click or band, picks its dots, and dragging it takes them along, bent as they were. Deleting a note leaves its dots behind.

From each dot the pitch slides to the next, lands on that dot's pitch by its step, and holds there. A note's first step is its own pitch; its bend moves from the step after. A dot counts in semitones from the note it sits in, so transposing the note or the whole clip takes the bend along. When a slide lands, the instrument's vibrato goes on around the new pitch; with the song's **Layered pitch** setting on (Song settings, Player options), the vibrato, any Vibrato or slide command and the instrument's pitch program go on under the bend throughout. The song's **Bend lines** setting (Song settings, Player options) decides how the pitch moves between two dots: evenly in the chip's frequency, as a slide moves in every SID tracker, so a long line curves ahead of a straight one - or evenly in pitch, straight as drawn.

**A slide into the next note** is a dot on each: where the slide leaves the first note, and where the line meets the second's start. A dot on a note's first step stays on that note's pitch - it is where the line lands - so the slide arrives exactly as the note is struck. Drag the first dot along its note to start the slide earlier or later; the later it leaves, the faster it goes.

A bend line runs on past a note's end into its **release**, as far as something there bends it: a dot past the end bends the fading note too. It also runs across **clip boundaries**: a note held over from the clip before is bent by the dots before this clip's first note, its line coming in from the clip's left edge.

A dot with **no note before it** anywhere on the voice - left behind when you delete the notes it bent, say - is drawn in the warning colour, even with **Pitch bends** off, and plays nothing; remove it, or drag it onto a note to bend that one.

A **glide** - from `Shift`+`G`, the Tracker view or an imported song - is drawn the same way: a line from the old pitch, a hollow dot where it arrives. **Drag that dot left or right** along the note's pitch to time the glide, from the note's own step, where it slides fastest, to the next note. The note gets a rate of its own, worked out to arrive where you leave the dot, which shows the glide's steps and rate; the instrument's own rate is untouched. A short slide between two low notes cannot land on every step - the rate is a whole number, and few are that small - so the dot settles on the nearest step it can. **Drag it up or down** instead and the glide becomes a bend. Moving the dot along the note keeps it a glide. Straying off it makes it a bend.

A **slide** from an imported song or the Tracker view - a portamento up or down, or a tone portamento, each an **FX.** mark in the command lane - is drawn the same way, as the song plays it; the line is worked out by playing the song, so it catches up a moment after each change.

Such a slide shows **hollow dots** where it leaves and where it ends. Cut short by the next note, its end dot sits on that note's first step, at the pitch it was heading for; a tone portamento that reaches its note first ends there, on the nearer step, and one already on its note has no dots and goes when its note's slides become dots. Where a tone portamento held its note straight after landing, the instrument's vibrato plays there once it is dots, as after any bend line.

A click leaves the slide as it is. **Drag** one of its dots and the note's slides become bend dots of your own, sounding as before until you move them, the drag going on from there; one undo brings back the imported slide. Dragged up or down on the next note's first step, that end dot keeps the pitch you give it. A **glide** that a portamento or a tone portamento slides on from, on the same note - an imported tone portamento often starts as one - becomes dots with it, ending where it reaches its note or where the slide after it takes over.

A slide in a clip the song plays at more than one transpose shows no dots, as it slides a different interval in each place: click its line to put a dot of your own there, and the note's slides become bend dots first, as this clip plays them, in the same undo step - the clip's other places then bend the same intervals. A slide running on past its clip's end ends where it is cut, in whatever clip that is, as long as every place the song plays that step is one the slide arrives at - a dot stored there is heard in all of them. If the step it ends on holds another command, that command moves to the voice's automation lane on that step - the **Voice lane** row of [the command lane](clips.md#the-command-lane) - and plays as before. Where it cannot, or a Vibrato command, a tie or the automation lane leaves no room for a dot on the step that stops the slide, the end dot sits on the step before and the slide arrives a step early.

A slide no dot can hold - its end on a step that also plays where the slide does not arrive, running on past a tie, or with no room on its end step or the one before - stays as it is: a click on its note's line adds nothing, and the status bar gives the clip, the step's tick and what stops it ([B02](errors.md#b02-slides-being-measured) and [B03](errors.md#b03-slide-stays-as-it-is)). Change it or remove it with its **FX.** mark.

**A take with the pitch wheel** writes its bends as dots too: as few as keep every bend line within a **tolerance** of what you played - 10 cents to begin with - and one wherever the wheel turns back, so the pitch a bend reaches is exact. A note struck with the wheel already pushed is written at the pitch you hear, the key and the bend to the nearest semitone, and bends from there: hold the wheel two semitones down and play E, and the take has D, bending up to E where you let the wheel go. For the rest of the session the take also keeps the wheel as played, drawn faint behind its bend lines while **Pitch bends** is on.

Pick two or more of a take's dots and a small **Tolerance** window appears. Drag its value up and the dots between the first and the last picked are fitted again with fewer; down, and they follow what you played more closely. The first and the last stay put; each drag is one undo step, heard on the next pass. The wheel is kept only until the editor closes, so a song opened again has its dots and no window; nor do dots you put down yourself.

With **Pitch bends** off, the lines that bend stay drawn and take no click. The timeline shows every clip's bends faintly over its notes too.

Each dot is also a **BND** mark in the command lane, so it cannot go on a step holding another command, nor where the voice's automation lane runs an **FX.**, **VIB** or **VBC**, which drive the voice's one effect too (see [Commands that compete](clips.md#commands-that-compete)).

## Around the clip

The clip editor is a window onto the whole voice. Scroll left past the clip's start, as far as the song's start, or right past its end, and the clips around it on the voice are drawn **dimmed**, each named as it comes into view, at the pitch they sound against this clip, transpose and all, with their pitch bends. Playback and seeking on the ruler go on through them.

The command lane's rows go on through them too, dimmed: their commands and velocities, and the automation lanes' events between the clips, each on its own row, so you see where along the voice the player spends its time on commands. The rows you switch on decide what is shown there, as for the clip.

Nothing outside the clip is edited from here: it is shaded, and a double-click there draws nothing. **Click** a dimmed clip, on its notes or its lane, to edit that one instead; a double-click does the same and nothing more. The view holds still: every note stays where it was, and the clip you left is now the dimmed one. Where the two clips are transposed differently, the keyboard moves rather than the notes.

## Shadow notes

With **shadow notes** on - the button beside the ear - the clip editor also draws what the other two voices play, as dashed outlines in each voice's colour under the clip's own notes, at the pitch they sound against this clip, transpose and all.

- **Click** a shadow note to edit its clip, the view holding still as for a dimmed clip: the note you clicked stays where it was, and the clip you left is drawn in shadow. The clip opens a moment after the click, once a double-click can no longer follow.
- **Double-click** a shadow note to draw this clip's note on top of it - the same note on two voices.
- Only a plain click on a shadow note opens its clip; `Ctrl`+click, a drag and the rest work as anywhere on the grid.
- `Alt`+`Up` and `Alt`+`Down` go to the clip on the voice above or below that plays the most of what is in view, the view holding still. A voice playing nothing in view is passed over, and from the last voice they go round to the first.

When a clip opens, and when **zoom to fit** fits its notes into the height, the shadow notes in view are fitted in too, so a bass two octaves under the clip's notes is in the picture.

## Arp notes

With **arp notes** on - the button with the steps, left of the shadow notes' - each note also shows what it plays beside its written pitch: the notes its instrument's **Pitch** and **Arp** programs step through, and those of an **ARP** on it, frame by frame in the player's order, outlined dashed in the note's colour. An arp note a frame or two long is a short filled bar, so a quick arpeggio reads as dotted lines, one per chord note. An **ARP** part way along a note restarts its arpeggio there, and a tie continues the steps at the tied note's pitch.

- A **Pitch** step playing a fixed note - usually a drum's - is left out, and so is a note's first frame, which sets up its sound and plays no pitch.
- An **Arp** program plays only with **Song settings**' **Arpeggio lane** on, as SIDbase and SidFactory2 songs have it; in another song only the **Pitch** program's notes are drawn.
- A note that glides in slides there and has none drawn. Arp notes stop where the next note's hard restart begins.
- They take no click: a click or a double-click does what it does on the grid there.

## The clip list

The **Clip list** tab, beside **Live clips** under the timeline, lists every clip in the song, one row per pattern, by number: its name, how many steps it plays and where - `V1 V3 x4` is four places on the first and third voices, linked copies of one clip. Below, dimmed, are the clips **kept off the timeline**.

- **Click** a row to pick it, with `Ctrl` or `Shift` for more: every place the picked clips play lights up on the timeline - while the pointer rests on a row, that row's alone. A clip clicked on the timeline is picked here too.
- **Double-click** to open it in the clip editor at the first place it plays; **Alt**+`Left` comes back to the list. Side by side, the clip editor opens on the other side and both stay.
- **Drag** the picked rows onto a voice on the timeline to put them there one after another, on the grid a moved clip lands on - or onto the ruler to put the first three one on each voice, each starting where you let go. Each is a linked copy, or with the timeline's copy keys held (`Alt` + `Shift` as SIDbase ships), a copy of its own; the new clips are picked on the timeline.
- A copy of picked rows pastes on the timeline too, one after another where you last clicked there, and in another song; clips copied in another song and pasted in the list are kept there.
- The right-click menu acts on every picked row when the row is one of them.

**Duplicate**, and **Paste** in the list, make copies with patterns of their own, kept in the list off the timeline until you drag them onto a voice - as GoatTracker keeps a pattern no order list plays. **Delete** on a clip the timeline plays takes it and every linked copy off the timeline, leaving it dimmed in the list; **Delete** on a dimmed one takes it out of the song. A clip whose last place you delete on the timeline stays in the list too. A clip kept off the timeline is not played, costs the song nothing, and must be placed before the clip editor can open it.

**Sort by name**, on the same menu, numbers the clips in name order, A to Z, with a number in a name read as a number and unnamed ones last. **Sort by timeline order** numbers them in the order the timeline first plays them, those kept off it last. Either way each clip plays what it did and linked copies keep sharing a number; the numbers Tracker shows change.

## The drum view

The **drum view** - the three diamonds in the toolbar - shows drums as a drum machine's grid does: every note of an instrument marked [Percussive](instrument.md#percussive) is a diamond, one width whatever its length, on the row of its instrument's **drum note**, whatever note it plays. Each drum has a shade of its voice's colour, so a kick and a snare on one voice read apart. Hover over a diamond for the note it plays and its instrument.

- **Click** a diamond to pick it, `Shift`+click or a band for several, and **drag** to move them in time; they keep their own notes, whichever row the pointer ends on. `Alt`+drag copies them.
- `Delete`, **copy** and **paste** work on the picked diamonds, a paste going on the step clicked with the notes' own notes. `Shift`+`Q` puts them back on their steps; a **double-click** opens a diamond's instrument.
- The other notes stay, **dimmed**, and take no click while the drum view is on. Nothing new is drawn in the drum view yet, and a diamond has no ends to drag or ties to make.
- With **shadow notes** on, the other voices' percussive notes show too, as faint diamonds in their voice's shades, and a click on one opens its clip, the view holding still; their other notes are dimmed.

Switching the drum view on or off leaves the view where it is; **zoom to fit** fits what is drawn.

## Notes with no end

Some notes in an imported song are bare triggers: gated on by the source format and never ended, so their length is whatever the instrument's Sustain/Release is.

The roll draws one as a **one-step head with a dim tail**. Resizing it authors a length that was not there: a real change to the song.

The tail is drawn as loud as the note plays: an instrument that decays to silence fades out along it, one that sustains stays lit until whatever comes next, and one whose gate falls on its own fades from there by its release. A note with an end draws its release the same way after its bar, for as long as it sounds. Both are outlined faintly, so where one ends shows once it has faded to nothing. Only the head is the note under the pointer - select, move and drag its right edge there; the tail is grid, so a double-click on it draws a note on that step, where the one before stops.

A note drawn with a plain double-click is one too. A note gets an end only when you give it one - dragging out its length as you draw it, dragging its right edge, or a gate off: moving, copying and pasting keep a note without an end as it is, and growing or merging clips adds none. Nor does a clip's end: a note still sounding there sounds on through any empty space before the next clip, until a note or a gate off stops it. Deleting a note also takes away any gate offs (`---`) left after it, up to the next note or command, so the next note put there sounds until whatever follows it.

## Note delay

A note recorded with **Quantize** off (Song settings, Player options) can sound a few frames into its step, as you played it. Its bar starts where it sounds and ends where it would have, that much shorter. Copied, or moved with **Snap to grid** off, it moves a whole step at a time and keeps its note delay; moved along the grid with Snap to grid on, it lands on its step. **Quantize**, on the clip's right-click menu on the timeline, puts every note of the clip back on its step; **Shift+Q** in the clip editor puts the selected notes back.

## Gate offs

A gate off (`---` in the Tracker view) is a step of its own: it lets go of whatever note sounds there, starting its release. It belongs to the voice, not a pitch, so each is drawn as a faint red wash down its column - whether it ends the note before, a note sounding in from an earlier clip, or nothing.

- `Ctrl`+**click** a step of the grid while a note sounds, on any row, to put a gate off there, in place of any gate on; `Ctrl`+click one to remove it.
- **Drag** its column sideways to move it, onto an empty step only.

A gate off straight after a note is that note's end: moving it moves the end, and removing it leaves the note without one.

## Gate ons

A gate on is the gate off's twin: it takes hold of the note again with no new note - the pitch that was sounding, the instrument going on where it was. The envelope comes back from wherever the release had got to, at the attack the voice has by then, so a slow attack set just before swells the note back in. GoatTracker calls it a key on and writes it `+++`, as the Tracker view does. It is drawn as a faint green wash down its column, the twin of the gate off's red one.

- `Ctrl`+`Shift`+**click** a step of the grid, on any row, to put a gate on there, in place of any gate off; `Ctrl`+`Shift`+click one to remove it.
- It belongs to the voice, as a gate off does, and takes no selection and no drag.

A gate on acts only where the gate is down - after a gate off, before the next note. One where a note still sounds is drawn all the same and does nothing until a gate off goes before it; SidFactory2 songs write held notes that way, so theirs show on every step a note is held. A gate on cannot bring back a gate the instrument's own **Waveform** program closed, only what a gate off let go of.

## The grid

The grid thins as you zoom out, as the timeline's does: a line a step while there is room, then fewer, down to the song's beats, its bars, every other bar and so on, by its **Time signature** and **Ticks a beat** (**Song settings**). With **Snap to grid** on (the magnet on the toolbar), what you put down or move lands on the lines you see: a drawn note's start and end, a moved or resized note, a command, a bend dot, a gate off, and the playhead put down on the ruler.

## The command lane

The command lane under the notes shows **everything** the clip's steps hold: nothing is hidden in a tab.

**The lane is rows**, one kind of thing to a row, which the box at its left switches:

- **CMD** - the clip's own commands, one to a step, going wherever the clip goes.
- **Voice lane** - this voice's automation lane on the clip's steps: a step can run two commands, the automation lane's being the second, and here it has a row of its own.
- **Velocity** - each note's velocity, its own sustain in place of its instrument's, on the step the note is struck.
- **Global lane** - the song's global automation lane - tempo, volume, the filter - on this clip's steps.

The editor remembers which rows you leave on, and opening a song switches on every row it has anything on, never one off. With a mark clicked, the box shows what it is and its numbers instead, until you click bare lane.

**`Shift`+`F11`, with the lane what you last clicked,** gives the lane the clip editor's whole room, the timeline staying above it; again, and the notes have their room back. With anything else last clicked, `Shift`+`F11` fills the window with the page as usual.

**Small lanes**, at the clip editor's foot, makes the rows a third as tall, so the notes have the room and the lane is still seen. The box at its left is too short then for the rows' switches: switch it off to use them. A mark you click still shows its numbers there, the box reaching up over the lowest keys when they need the room.

Each mark is a **block filling its step's column** on its row, coloured and tagged by what it is. A plain value - a cutoff, a tempo - fills its block to that value, so a run reads as a shape; a command that is not one number - a swing word, a filter's routing byte - is a labelled block. An **ARP** writes its arpeggio's name on its block, with an arrow pointing up where its steps rise in order and down where they fall. Give arpeggios short names, such as `Gmaj7`; one without a name leaves its block blank, and its hover shows its offsets.

**On the Velocity row** a velocity is a bar filled to its value: drag it up or down, or double-click the row under a note to give the note one, starting at what its instrument sustains at, so nothing changes until you drag it. With several velocities picked, dragging one, or typing a value into its box, sets them all to it. Its `x` gives the note its instrument's own back. A tied note takes none, nor does a gliding one, whose glide byte is its rate. A velocity stays with its note and never moves on its own.

**Hover a mark** for what it is in full, in the form you authored it: a Vibrato's period and swing, a swing's cycle, an envelope's pair. Zoomed out too far to aim at the marks, hovering **fans the crowd out** into a row above the lane, each entry leading to its mark; the row stays up while the pointer is in it, and for a moment after it leaves.

**To change a value**, drag its bar up or down, or click it and use the lane gutter's fields, which show operands, not raw bytes. An operand the chip takes as nibbles - an envelope's attack and decay or sustain and release (**ADS**, **AD.**, **SR.**), a filter's resonance and routing, the volume, a filter route - is shown and typed in hex, a digit to a nibble (see [Hex](eightbit.md#hex)). The first move decides: up or down sets the value, sideways moves the command (below). With **shift** held, a dragged value - a bar or a number on a block - moves an eighth as far as the pointer, from where it is rather than jumping to the pointer, and keeps its place when shift comes up.

Three commands show their parts in the gutter rather than their numbers:
- a bend point's **semitones** are signed, down under 0 and up over it, with **fine**, 256ths of one, added to them;
- a Vibrato's **leg**, and on **depth**'s line the switch that makes the depth follow the note;
- a swing's **steps**, and the frames each adds.

**Zoom in** (`Ctrl`+wheel over the roll) and each block wide enough draws **its own numbers**, a named row per operand: the gutter's operands, limited the same way. Drag a row **left or right** to set its operand; up and down stays the block's own value.

**To remove a command from a step**, **double-click it** - at any zoom - or click the small **`x`** at its block's top right.

**To pick several**, `Shift`+click them or drag a band from bare lane across them, on any rows.

**To change several at once**, pick them and change one: every picked command of its kind takes the value, in the part you changed only, and every picked velocity takes a velocity's.
- With **relative** on - the switch under the gutter's fields while several of a kind are picked - each moves by as much as the one you change instead, from its own value, and stops at its own ends.

**To move a command to another step**, drag it sideways by its name or its block, anywhere but its numbers and its `x`; a drag of one of several picked moves them all as far. Each goes only onto a step holding nothing of its kind, passing over one that does; a drag that would land one on something you are not moving stops at the last step they all could. A drag is one undo step.

As with notes, `Alt`+drag drops copies.

**To move commands between the clip and the voice's automation lane**, drag them between the **CMD** and **Voice lane** rows, along as well, as far as you like. A command goes onto the lane wherever the song plays its step - every linked copy of the clip included - and runs there as the step's second command, exactly as it ran in the clip; an event goes into the clip only where every place the song plays its step has the same one, so nothing anywhere starts or stops playing it. The voice's automation lane takes **MRK**, **ADS**, **AD.**, **SR.**, **CTO**, **FX.**, **RPT**, **VIB** and **ARP**; where a command can't go, the drag stays where it last could, and the reason shows in the status bar ([L04](errors.md#l04-not-moved-to-the-other-row)).

**To copy commands**, pick them and `Ctrl`+`C`: operands and all, onto your system's clipboard as text too, for another song, or a chat and back. Click a step and `Ctrl`+`V` lays them down from there, as far apart as they were, each on its own row: a command into the clip, an automation lane's event onto its lane, a velocity onto the note struck there. A block of commands copied in Tracker pastes here too. `Ctrl`+`X` cuts and `Delete` removes them; these keys act on the lane while it is what you last clicked.

A field offers only what its command accepts **in this song** - a speed or a program index runs to as many entries as the song has - so a value that could not be exported cannot be entered. Where a value already in the song is outside that - an imported tempo faster than the field's own limit, say - the field **shows it and leaves it alone**; only a drag or a typed value is brought into range.

**To put a command on a step**, double-click an **empty** part of a row and pick from the short list there. Only commands the player plays are offered - on the Voice lane and Global lane rows, those that lane takes, the pick going onto the lane. `Esc` closes the list, not the clip editor.

**To change what is on a step**, click its mark, then the button showing the command at the head of the box beside the lane, and pick another to replace it.

Commands live in a lane *parallel* to the notes, not attached to them: editing one never touches a note, and a command needs no note on its step - a tempo change on an otherwise empty row still fires when that row plays. Moving notes is the one exception, and only while the **anchor** on the toolbar is on: a note moved or copied takes along the commands on the steps it sounds - from its own step to its end, the gate off ending it included - and the voice's automation lane events on those steps, wherever the song plays them. With the anchor off, every command stays on its step.

### The automation lanes

The voice's **automation lane** - the **Auto** row under its track on the timeline - holds commands too, at places in the song rather than in a clip, as does the song's global lane at the top of the timeline. Their events in the clip appear on the **Voice lane** and **Global lane** rows, **outlined dashed**.

They are edited as the clip's own are, and every change goes to the automation lane. A voice lane's event moves with the clip and its notes while the **anchor** is on (see [The anchor](toolbar.md#the-anchor)), and stays where it is in the song while it is off; a linked copy of the clip elsewhere does not have it. The global lane's events stay where they are in the song either way. An event goes onto no step where its lane already has one.

### Commands that compete

Two commands that set the same thing on the same step **compete**: the player runs both and only the last is heard, the other costing data and time each frame for nothing. Two **SWG**s compete, and so do a **TMP** and a **SWG** (both set the tempo), an **ADS** and an **AD.** or **SR.**, a **velocity** and an **SR.** or **ADS** on its note's step (both set the sustain after the note starts), **FLT** and **FRT** (the filter's routing), any two of **FX.**, **VIB**, **VBC** and a bend dot on one voice (the voice has one effect), two **ARP**s on one voice (its arpeggio), and two **NST**s on one voice that set the same switch. The tempo, the volume and the filter are the whole song's, so they compete across voices and with the **Global lane** row; a voice's own things compete only on that voice, in its clip and on its **Voice lane** row.

**A command that would compete is dimmed.** Hover it in the double-click list to see what it would compete with. A drag stops at the last step it could go to, and a paste, a velocity or a bend dot that would compete isn't added ([C02](errors.md#c02-commands-compete)).

**A pair already in a song** - a clip moved or copied so that its command meets another, or a song imported that way - is drawn in the **warning colour**, both commands, here and on the timeline's lanes. Its hover says what it competes with and which of the two the player keeps: the one it runs last - the global lane's first, then each voice in turn, and on a voice its lane's before its clip's.

Every opcode, its parameters and where it may be entered are on the [Commands](commands.md) page.

## Keyboard summary

| Key | Action |
|---|---|
| `Up` `Down` | Move the selection a semitone |
| `Shift`+`Up` `Down` | Move the selection an octave |
| `Shift`+`T` / `Shift`+`G` | Tie / glide each selected note to what sounds before it |
| `Delete` / `Backspace` | Delete the selection - or, after a click in the command lane, the marks picked there |
| `Ctrl`+`A` | Select every note of the clip |
| `Ctrl`+`D` | Copy the selection after itself, on the next beat it reaches |
| `Ctrl`+click | Put a gate off on the step, or remove it |
| `Ctrl`+`Shift`+click | Put a gate on on the step, or remove it |
| `Ctrl`+`C` / `X` / `V` | Copy / cut / paste the notes or the command lane's picked marks, whichever you last clicked in; a paste starts on the cell or step you last clicked |
| `Shift`+`F11` | With the command lane last clicked: give it the clip editor's room, and again give it back |
| `Ctrl`+`Z` | Undo (the last 256 steps) |
| `Ctrl`+`Shift`+`Z`, `Ctrl`+`Y` | Redo |
| `Esc` | Close the clip editor |

Arrow keys and Delete reach the roll only while no text field has focus and the notes are what you last clicked: after a click on the timeline they act on the timeline's clips, the clip editor still open.

## While it's playing

Editing while it plays is fine: an edit rebuilds the song image, and playback swaps it in without stopping.
