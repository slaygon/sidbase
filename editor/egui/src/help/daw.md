# The DAW view

The default view: one track per SID voice, and a column of oscilloscopes showing what each voice is doing now.

## Anatomy of the window

The bands, top to bottom:

- **menu bar** -- File, Edit, View and Help: project open/save, snap, chip reset, settings, the pages, the help window.

- **toolbar** -- Rewind to start, the clip's start, stop, play, the clip's end and record, then the Loop and the metronome, snap, follow, and the view toggles; every button is on the [Toolbar](toolbar.md) page.

- **timeline** -- The ruler, the [markers](daw.md#markers), the three voice tracks, their automation lanes and the scope column. The handle under it sets the rows' height.

- **tab strip** -- Clip editor, Instrument, Live clips, Clip list, Song settings, Capacity, Export, Import, always under the timeline.

- **middle panel** -- The picked tab, one at a time. Clicking the open tab closes the panel, leaving the strip.

- **side by side** -- The button at the strip's right end splits the middle panel into two sides, each with its own strip. Drag the line between them to share the width; double-click it for halves. The side last clicked in is the one you are working in, its tab's top line bright: `Esc` closes its tab, and a tab opened from elsewhere - a double-clicked clip or note, a toolbar button, a link - stays where it already shows, else goes to an empty side, else to the side you are not working in. Picking a tab shown on the other side swaps the two.

- **status bar** -- Why an edit did something other than you asked, or nothing, as a code and one line. It stays until clicked, which opens the code's entry on the [Error messages](errors.md) page. The **x** before it clears it without opening the page.

## The three voice tracks

V1, V2 and V3 are the SID's three oscillators; there is no fourth, so no "add track".

Each track header has the following; a right-click on **R**, **L** or **A** gives it a key or a button on a MIDI controller (**Learn MIDI**) that then does what a click does:

- **R**, **M** and **S** - record-arm, mute and solo for that voice. Mute and solo are saved with the song but are not edits: they take no undo step and do not mark the song as changed, so the file keeps those of its last save. While a voice's **R** is on, your keys (QWERTY or MIDI) play on the R voices alone, and the R voices' own clips are quiet whenever the song plays, so a part can be practised over the song as it will be recorded. With the transport's **Record** on too, **playing is recording**: what you play lands as a clip named **Take** on top of what was there, and nothing underneath changes - move or delete the take and the old clips play again ([Recording](toolbar.md#recording) has the rest). The mod wheel, with nothing learned onto it, is the **vibrato stick**, which a take records as Vibrato commands ([The piano keys along the bottom](instrument.md#the-piano-keys-along-the-bottom)); the pitch wheel's bends land as bend dots on the take's notes ([Pitch bends](clips.md#pitch-bends)). Knob turns are not recorded yet, though with **Take logs** on (**Preferences > MIDI**) a take's log keeps them.

- **L**, left of **R** - **legato** for that voice's play-along. With one voice armed, a key played while the voice still sounds another **ties** to it: the pitch moves and the envelope and the instrument's programs go on, as a tie written into the notes plays. Letting go of the newer key ties back to the one still held, and a take records the ties into the clip. It applies while stopped, paused and recording, and while the song plays with a voice's **R** on or with your keys on a voice that has no clips of its own; while the song just plays, a song with no ties of its own starts each note again. With more than one voice armed, every key starts its note again.

- **A**, left of **L** - **Arp mode**: the keys held on that voice play as an **arpeggio** on it alone, as an ARP command plays one in the song, rather than spreading over the armed voices. Adding a key or letting one go changes the arpeggio under the note without starting it again; letting go of the last key ends the note. In the voice's right-click menu, **Order** plays the chord **Up** from its lowest key, **Down** from its highest, or **As played**, in the order the keys went down - the keys of one chord, pressed together, from the lowest up - and **Speed** is how many frames each step lasts, 1 to 16. While Arp is on, the speed shows after the octave as a divider - **/2** is a step every second frame - and a right-click on it learns a knob or a slider on a MIDI controller (**Learn MIDI**), to turn the speed as you play. In the compact header, the switch is in the voice's right-click menu. An arpeggio needs an instrument whose pitch program plays relative steps, as the ARP command does; while the song plays, a voice with clips of its own plays your keys plainly unless its **R** is on. A take with **R** on writes each chord as an **ARP** command on its lowest note, the keys grouped into chords as [Arp strike window](preferences.md#arp-strike-window) has it. Each ARP plays one of the song's arpeggios - the same one wherever the steps and the speed are the same, a new one where the song has none - which [Name recorded arps](preferences.md#name-recorded-arps) can name by its chord. Where the song's **Arpeggio lane** is off (Song settings, **Player options**) an ARP would play nothing, so the take keeps the first note of each chord instead ([M01](errors.md#m01-take-kept-without-arpeggios)). The setup is saved with the song, with the voice's instrument and octave.

- the voice's **play-along setup**, after its name: the number of the MIDI controller its keys come from (none while it takes them from every one, **K** for the computer's keys), then the instrument and the octave it plays at, dimmed while they are the toolbar's **Instr** and **Oct**. Right-click the header anywhere but its buttons to set them. An **Instrument** or an **Octave** set there is the voice's own, and its **x** gives it back to the toolbar's; `F5` to `F8`, or the buttons learned onto **Instr** and **Oct** on a controller, move only the toolbar's, which every voice without its own follows. **Keys from** is any controller, the computer's keys, or one controller. **Keys** is the range of that controller's keys the voice takes, from the lowest to the highest - type them, or press **Learn** and play the two keys on the controller. A controller given to a voice plays that voice only, and voices given the same controller share its keys as armed voices do, so one keyboard can be split: the lower keys to a bass on one voice, the upper ones to a lead on another. A controller no voice is given, and the computer's keys until one is, play the voices left on **Any**. The instrument and octave are saved with the song; the controllers and ranges are kept on this computer, with the rest of **Preferences > MIDI**.

- a **level meter**, live even while the scopes are hidden.

- an **FLV** tag on the voice that drives the filter's cutoff: the SID has one filter, shared by all three voices. It is a song setting, fixed for the tune.

- an outlined **filter mark** on every voice the filter is filtering right now, its curve the filter's mode: low-pass, high-pass, band-pass or a combination (low + high is a notch). A flat **red** line is a voice routed through the filter with no band open: silenced. FLV says who drives the cutoff; this says who is heard through it - the song's routing, which can change many times a second and can include voices that are not FLV. It stays up while paused, so a note you play along on a routed voice sounds filtered with the reason on screen.

- a collapsible **Auto** row - that voice's automation lane.

In a narrow window the headers go **compact**, about half as wide, and the level meter slims to a few pixels. The voice's name leaves the header - the tracks are always V1, V2 and V3, top to bottom - and so does its play-along setup, which the right-click menu still sets.

**SID quirk:**

Muting a voice does **not** zero its control register. A muted voice keeps its sync, ring-modulation and test bits, which steer its accumulator, the one a neighbour's hard sync or ring modulation reads; it loses its gate and its four waveform bits. So it makes no sound of its own, while the voices that read from it play on unchanged.

## Clips, and what a repeat means

A clip is a window onto a stored pattern - an offset and a length, not a copy of the notes. Resizing a clip changes how much of the pattern plays; the rows outside the window are kept, drawn dimmed, so a clip shrunk and grown again gets its material back.

Dragging moves a clip, or all the selected clips with it; an edge trims it, or the same edge of each selected clip, as far, held back where one would go under a step or before the song's start; `Ctrl`+click splits it. All three land on the grid when snap is on. `Alt`+drag leaves the clips where they were and drops a **linked copy** of each: the very same notes, so editing either one changes both; hovering a clip lights every clip linked to it. `Alt`+`Shift`+drag drops a plain **copy** instead - the same notes to begin with, each going its own way from there.

**A small window.** The rows zoom out on their own to fit the timeline's room, down to a bar a few pixels high, and come back as the window grows; a row height you set (`Ctrl`+`Shift`+wheel over the lanes) is kept and returns with the room. A clip too small for its notes, in either direction, draws as a plain coloured block. The scope boxes appear only where the timeline shows their rows.

**Zoom to fit.** The two buttons in the corner over the track headers, or `F` and `Shift`+`F`: the first fits the whole song across the lanes, the second lets the rows grow to fill the room the timeline may take, and they go on filling it as the window changes. Either again gives back the zoom from before - unless you zoomed or scrolled in between, when it fits again. The keys change the view, not the song, so unlike the clipboard keys they work whenever the timeline is open, wherever you last clicked. `Ctrl`+drag on the ruler zooms to the stretch dragged over, the playhead and the locators left where they are.

A page you store keeps the zoom across (**View > Shortcuts page...**). Stored fitted, its key fits the song again, as long as the song is by then. Otherwise it comes back at the zoom it had. The pages as they ship leave the zoom as it is.

**The scroll bar** under the rows: its thumb is the part of the song in view, so it narrows as you zoom in. Drag it to scroll, or press beside it to centre the view there. Drag either end of it to zoom, the other end staying where it is.

**The handle under the timeline.** As you drag it the timeline ends at its last row, the automation lanes growing and shrinking with the voices, and the panel under it gives up the room or takes it - down to its least, where the rows stop growing. Double-click it for the row height from before your last drag. The row height belongs to the page: a page you store keeps it (**View > Shortcuts page...**), rows filling the room with `Shift`+`F` included, and its key puts it back; the pages as they ship open on the height the editor starts with.

**Double-click empty lane space** to create a clip there, sixteen steps long.
**Double-click a clip** to open it in the clip editor.
**The ruler numbers the song's bars** - the beats of its **Time signature**, each **Ticks a beat** long (**Song settings**) - and marks the beats and, where the zoom leaves room, the steps; the clip editor's ruler too.
**Click or drag on the ruler** to put the playhead there - on the nearest grid line when snap is on. The ruler has two halves, as Cubase's does: the **lower half**, and the playhead's arrow above the ruler, move the playhead wherever the locators are, even on one of their points. The **upper half** is the locators': drag the locator start point, the locator loop point or the locator end point there, or drag the band between them to slide all three, and the locators go on; a click in the band still moves the playhead. The locator end point stays at least a step past the locator loop point, and takes it along when dragged onto it or past it. With snap on, the locator points land on the grid as the playhead does. The band is green while the locators are on and a faint red while they are off.
**Shift+drag in the strip above the ruler**, or on the ruler, to set the **record range**: a red bar in that strip, where a take records ([Recording](toolbar.md#recording)). Drag the bar to move it, Shift+drag one of its ends to move that end, and Shift+click it to remove it; a click on it moves the playhead, as one beside it does.
**Double-click the ruler** to play from that point; in the upper half, on the locators' band, a double-click turns the locators on or off instead. **Right-click the ruler** for **Set locator start point**, **Set locator loop point** and **Set locator end point**, which put that point where you clicked, snapped as a drag would be, and turn the locators on - a point set past another takes that one with it, so on a new song **Set locator end point** alone puts the locators from the song's start to there. The menu also holds **Learn MIDI** for the record range's start and end, for controller buttons that put them where the song is, and with a record range set, **Clear record range**. What the locator end point does - go back to the locator loop point, or stop the song - is the transport's **Loop** ([Transport](toolbar.md#transport)).

**`Esc` gives up a drag.** While moving, linking, copying or resizing clips, or dragging a
selection band, `Esc` puts everything back where it was: nothing is recorded, and the tab under
the timeline stays open. Letting go after that drops nothing.

**Selecting clips.** `Shift`+click takes a clip into the selection, or out of it again. A drag
that starts on empty lane space draws a band, and so does `Shift`+drag from anywhere in the rows:
every clip the band touches joins the selection. `Enter` opens the clip selected first in the
clip editor - of a band's, the one furthest left. When a take lands, its clips are the selection,
the one recorded last first, and the keys are the timeline's: `Enter` opens that clip, and
`Delete` takes the whole take away.

**Copied clips paste into another song too.** A copy goes on the computer's clipboard as text, to
paste with `Ctrl`+`V` in another song, or to send in a chat or a text file to someone working on
the song with you. In another song the clips' notes play that song's instruments of the same
numbers, and their commands and glides that use this song's curves, arpeggios or speed table are
left out. `Ctrl`+`Shift`+`C` - **Copy with what it uses** on the clip's menu - copies the
instruments the clips play and the curves, arpeggios and speed-table rows they use as well, so
they play the same anywhere: a paste uses what the song already has the same and adds the rest.

**`Shift`+click a voice's track header** to arm that voice for play-along beside the ones already
armed, or to disarm it, as `Shift`+`1` / `2` / `3` do; a plain click arms that voice alone.

**Merge**, beside the help lens at the far right of the toolbar, merges the adjoining selected
clips.

**Right-click a clip** for a menu: open it in the clip editor, split it where you right-clicked,
merge it with the next clip on its voice, copy, copy with what it uses, cut, paste here, delete,
and put a linked copy or a plain copy straight after it; **Quantize** puts every note a recording placed
late (**Quantize** off) back on its step. Each entry shows its faster gesture - `Ctrl`+click
splits, `Alt`+drag links - and the two copies straight after it have keys: `Ctrl`+`D` for the
plain copy and `Ctrl`+`Shift`+`D` for the linked one, with the anchor on taking the clips'
automation lane events along as `Alt`+drag does. A right-click on a clip that is not selected
selects it alone; on one that is, the menu acts on the whole selection, Merge included. Like any
click, it puts the paste place where you right-clicked and the keys on the timeline.

**Where a paste lands.** Every click in a voice's lane - on a clip or on empty space - puts the
**paste place** there, snapped to the grid and drawn as a blue I-beam. `Ctrl`+`V` lands the
earliest clip on the place, on its voice, and the others keeping their distance from it, on top of
whatever is already there, which stays underneath. The place then moves to the end of what came
in, so `Ctrl`+`V` again lays the next copy right after it. Before any click, a paste lands at the
playhead on the focused voice. A right-click on empty space in a voice's lane puts the place there
and offers **Paste here**.

**Arrow keys.** With the timeline focused, `Left` / `Right` go to the previous / next clip on the
place's voice, and `Up` / `Down` to the voice above / below - onto the clip there or, where that
voice has none, onto the empty spot. The place moves to the start of the clip they land on, and
that clip is selected; with `Shift` held it is added to the selection instead, so `Shift`+`Right`
gathers a run of clips for **Merge**.

**The keys follow your last click.** `Ctrl`+`C`, `X`, `V`, `Delete` and the arrows act on the part
of the window last clicked in - the timeline, the clip editor's notes, its command lane, or the
instrument editor - so with the clip editor open you can still copy a clip on the timeline and
paste it somewhere else there.

## Finding every copy of a pattern

**Hovering a clip lights up every clip that shares its pattern** - brighter fill, a paler border - across the arrangement and all three voices; not during a drag, where a moving clip would strobe its whole family.

## F9: where does this instrument play?

With an instrument selected in the instrument editor, `F9` shows every clip that plays it with a green border, fading out over about a second, at any zoom - even with the clips only a few pixels wide.

## Markers

The **Markers** row, over the Global lane, marks places in the song. They are numbered from the song's start, and each can have a name beside its number.

- Double-click the row for a marker there, on the grid while **Snap to grid** is on.
- Double-click a marker, or click its **x**, to take it off.
- Drag a marker to move it, on the grid too. It does not go onto another.
- Click a marker to put the playhead on it.
- Right-click a marker to name it: `Enter` or a click away keeps the name, `Esc` the one it had.

The keys that take the playhead to the marker before it or after it, or to markers 1 to 9, ship with none: give them some on the [Keys](input.md) page. A WAV export holds the markers as cue points, where the file plays them. The markers are saved with the song.

## Automation lanes

A collapsible **Auto** row under each voice track, and one more at the top for the whole song: the automation lanes, song-anchored parameter changes as opposed to an instrument's note-anchored ones.

Which parameters each of the four accepts is fixed, following from what the parameter *is*:

| Lane | Accepts | Why |
|---|---|---|
| **Global** | `TMP` `VOL` `FLT` `SWG` `CTO` | The whole song's: tempo, master volume, filter routing and cutoff, swing. |
| **V1 / V2 / V3** | `MRK` `ADS` `AD.` `SR.` `CTO` | One voice's: its envelope, its host-sync marks. |

Expanded, a lane splits into one automation track per parameter: views over one mixed stream of events, not separate storage, so an event appears in exactly one track and nothing can drift out of step. A continuous parameter such as cutoff draws as a stepped breakpoint envelope you can drag; an event rather than a value, such as a Mark, draws as a labelled block across its step - anywhere on the block grabs it, a double-click opens it, a right-click removes it. A collapsed lane shows each of its events as such a block too.

**Several events at once.** A click on an event picks it, `Shift`+click adds one or takes it out, and a `Shift`+drag band picks every event it touches, on any tracks, with the clips under it. Dragging a picked event moves them all as far, each onto a tick its lane holds nothing else on, stopping at the last place they all could; with `Alt` held as you let go they stay, and copies go down there instead - `Alt` can come down once the drag is under way, where a window manager takes it before a press. `Delete` removes the picked ones. Each of these is one undo step, and one event dragged alone sets its value too, as before.

The **+** on an open lane adds a track for a parameter; its list shows how many events each one has. The **-** on a track hides it and leaves its events in the song, where they play as before. A lane shows a track for every parameter it has events of. A track you hid stays hidden until you add it back with the **+** or open another song.

A voice lane's events in a clip also appear on the clip editor's **Voice lane** row, and the global lane's on its **Global lane** row, outlined dashed, and are edited there as well ([The automation lanes](clips.md#the-automation-lanes) on the Clip editor page).

**The anchor**, on the toolbar, keeps a voice lane's events with the clips you move: a clip dragged along its voice or onto another takes the events in the part of it that plays - not those under a clip on top of it - onto the voice it goes to, as far as it goes, and an `Alt`+drag's linked copy or plain copy takes a copy of them; an event already where one lands gives way to it. The global lane's events stay where they are, and pasting, trimming, splitting or deleting a clip leaves every event where it is. With the anchor off, the events stay on their ticks whatever the clips do.

An event is not put down or moved onto a step where it would **compete** with another command - two that set the same thing, such as two `SWG`s on one step, of which the player keeps only one; the status bar shows the command it would compete with ([C02](errors.md#c02-commands-compete)). An event that already competes - a clip moved under it, say - is drawn in the warning colour, its hover saying which of the two the player keeps. [Commands that compete](clips.md#commands-that-compete) has the whole list.

**Worth knowing:**

`CTO` (cutoff) is the one opcode allowed on both kinds of lane, and the two are not equivalent. From either it writes the filter's cutoff, but only the **global** lane arms the instrument's filter release, so a cutoff on a voice lane moves the filter without handing ownership over. The interface will let you know where you author it.

## The scope column

Down the right of the timeline, one box per voice, with the main output waveform along the foot of the window - the piano keys instead while the instrument editor is open ([The piano keys along the bottom](instrument.md#the-piano-keys-along-the-bottom)). Four display modes, picked with the **OSC / WAVE / ENV / FFT** switch, which shows when you hover over the scopes:

- **OSC** -- The raw oscillator, before the envelope.

- **WAVE** -- The voice's audible output.

- **ENV** -- The envelope generator's level.

- **FFT** -- The voice's audible output as an FFT analyzer's curve, with the [FFT tilt](preferences.md#fft-tilt) and [FFT smoothing](preferences.md#fft-smoothing) the spectrum has.

Click a scope box to mute that voice. Drag the column's left edge to widen it. Any box can be maximised over the work area.

The scopes share one fixed gain, so a quiet sound looks quiet; [Normalise scopes](preferences.md#normalise-scopes) gains them to the loudest voice instead.

## The Inspector

**View > Inspector** (`Ctrl`+`I`) opens a window of what you have picked where you last worked: the instruments picked in the list, the notes and commands picked in the clip editor, or the automation lane events picked on the timeline. Its first line says what it shows. Each value is the one they share, or **mixed** where they differ, and a value you set there goes to all of them, as one undo step.

- Commands show their parts as the clip editor's gutter does. An **ARP**, **VBC**, **RPT** or **NST** is picked from its list in the gutter.
- **Detach** moves it to a window of its own; **Attach** brings it back.
