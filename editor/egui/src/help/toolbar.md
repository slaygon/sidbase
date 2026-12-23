# The toolbar

One row, left to right: transport, the Loop and the metronome, Snap to grid, Follow playback and the anchor, the views, the view switch, the note-entry defaults, what each voice is playing, the position, the player's raster time, and at the far right Merge - while the timeline holds clips it can merge - and the help lens.

## Transport

Six buttons at the far left, and **Loop**, **Chase notes** and the **Metronome** beside them.

| Button | Does | Key |
|---|---|---|
| **Rewind to start** | The song back to its start, the transport as it was: playing, it plays on from there. |  |
| **To the clip's start** | The playhead to a clip's start, by where the keys are: with the clip editor's, the open clip's start, and from there the start of the clip before it; on the timeline, the start of the clip it is in or the clip before, on the voice of the clip last clicked. Dimmed in Tracker. | `Ctrl`+`Left` |
| **Stop** | Each press goes a step further back, never forward: playing, it pauses where the song is; again, the playhead goes back to the locator start point on the DAW view's ruler, if that lies behind it, and Play goes on from there; again, the song goes back to its start and stops, its default tempo restored, so an accidental `TMP 00` is never a dead end. |  |
| **Play / Pause** | One button for both, lit green while the song plays. | `Space`, `F2` |
| **To the clip's end** | **To the clip's start** the other way: the open clip's end, and from there the start of the clip after it; on the timeline, the start of the next clip. | `Ctrl`+`Right` |
| **Record** | On, lit red - its border flashing while a take runs - the voices armed with their **R** (in the DAW view's track headers) record as the song plays. A Stop or a Pause switches it off. Double-click it for **Loop takes**. See [Recording](toolbar.md#recording). |  |
| **Loop** | On each time the editor starts. While on, playback that reaches the locator end point - the end of the band on the DAW view's ruler - goes back to the locator loop point and plays on. Off, it stops there, a take with it and **Record** off, and the playhead goes back to the locator start point. With the locators off, the locator end point does neither. |  |
| **Chase notes** | Not kept between runs. On, playback that starts in the middle of a held note - from the playhead, after a count-in, or a jump made while the song plays - plays that note there from the start of its instrument, at the pitch a tie took it to, so a long pad or a chord is heard at once. |  |
| **Metronome** | A click on every beat as the song plays, the first beat of each bar an octave above the rest. A note is heard a little after its step begins - the SID's envelope can wait more than a frame - so the clicks wait too, all by the same time: the median of when the song's beats are heard on the voices you hear, up to 80 ms. Double-click it for its options: the song's time signature, Ticks a beat and count-in, and the click's note and volume - the same rows as the **Song settings** page. |  |

`F1` plays from the top. `Space` and `F2` play from the playhead, as **Play** does - in Tracker, from the cursor row. `F3` plays a clip round and round: the clip open in the clip editor, else the clips picked on the timeline - from the first one's start to the last one's end - else the clip under the playhead on the voice of the clip last clicked, and in Tracker the clip under the cursor. The other voices play what they play there, until a pause, a stop or a jump of the playhead; the song's own loop stays as it is, and **Record** goes off. `Shift`+`F3` plays the record range round and round the same way. These are the keys as SIDbase ships them: **Preferences > Keys** changes any of them.

Right-click any of the nine for **Learn MIDI**, then press a button or a key on a MIDI controller to have it click the button; **Forget MIDI** in the same menu removes it. **Record**'s and the metronome's menus also have **Settings**, which opens the options their double-click does. A controller that sends MIDI's own Start, Continue and Stop - an Edirol PCR's transport buttons do as it powers up - needs nothing learned: Start plays from the song's start, Continue plays on, and Stop pauses, keeping the place for Continue, each time - never going back as the **Stop** button does when pressed again.

**View > Detach transport** moves the nine from the toolbar into a small window of their own, with the position's clock and bars side by side, which the toolbar keeps too. The window stays over the editor's. Closing it, or choosing the entry again, puts the nine back on the toolbar. Keys pressed while that window has the focus do what they do in the editor's window. The entry has no key as SIDbase ships: give it one in **Preferences > Keys**, where a MIDI button can be learned onto it too. The editor opens with the transport where you left it.

### Recording

Arm a voice with the **R** in its track header, switch **Record** on, and play: that is a take. An armed voice's own clips are quiet whenever the song plays - with **Record** off too, so a part can be practised first. What you play on it (QWERTY or MIDI keys) is drawn in red on the voice's row as you play, and when the take ends it lands as a clip named **Take** on top of what was there, in one undo step. Everything you play lands where you heard it, so the take plays back as you heard it.

With the locators on, a take waits for the locator start point: play from before it and the song plays up to the locator start point, with the count-in and the metronome as they are set, and the take starts there, as it does when **Record** goes on with the song playing before the locators. Its clip runs from the locator start point - or the locator loop point, for a lap after the first - to the locator end point, whatever you played in it; a lap you play nothing in leaves no clip. With the locators off, a take's clip runs from its first note to its last.

To record only part of the song, set a **record range**: **Shift+drag** in the strip above the DAW view's ruler, or on the ruler itself, and a red bar in that strip marks where a take records. A take then waits for its start the same way, leaves out what you play past its end while the song plays on, records again each time a lap brings the song back into it, and its clip is the range's length. A key played on its start a little early, or held down into it, lands on its start. While a range is set it does all this in place of the locators, on or off. Drag the bar to move the whole range, **Shift+drag** an end to move that end, and **Shift+click** the bar - or right-click the ruler for **Clear record range** - to remove it. The range is saved with the song. Its start and end can be buttons on a MIDI controller too: right-click the ruler for **Learn MIDI for the record range's start** or **...end**, then press the button. A press puts that end where the song is - as you hear it, while it plays - on the grid when **Snap to grid** is on, one undo step a press; with no range yet, or past the other end, the other end goes a bar away. Pressed while a take waits for the range's start, a new start the song has already reached starts the take there and then.

**A take comes in clips the size of the song's own.** Where it records, it takes the length most of the other voices' clips there have, starting and ending its clips where theirs do. Empty clips do not count, such as the empty bar each voice of a new song starts with, nor do an earlier take's clips, which are only as long as what was played on them, so a take is not cut where one on another voice ends; a take's clip you rename counts like any other. Where the other voices have no such clips, its clips are four bars of the song's **Time signature** (**Song settings**), counted from the song's start. A clip of the take with nothing in it - no note, no release, no command - is left out. If a note you held runs on through it, the clip stays, so the note is not cut short:

- where the voice has something of its own
- past the song's end
- past the voice's own end, if it starts over there by itself

With **Record** on and a voice armed, playback past the end of the song plays on in silence for as long as the take runs, as it does wherever the locators reach past the song's end - for recording after the song, or looping an empty stretch to play into. Otherwise playback that reaches the song's end goes back to its start, as the exported song does.

A Stop or a Pause ends the take. Clicked with the song playing, **Record** on starts a take there, and the note the armed voice was sounding goes quiet; off, the take ends there and lands, and the song plays on with the voice back on its own clips. A voice handed back mid-note comes back at its next untied note, as it does after you move the playhead into the middle of a note.

With a **Count-in** set (the metronome's options, or **Song settings**), Play counts that many bars in first, **Record** counting the beats still to come down to 1 in place of its dot, and the take starts after them - the song waiting until the clicks are done, or playing its own bars before the take, as **Count-in plays** says. The clicks keep the song's tempo and swing where the take starts. The metronome clicks during a take unless **Click while recording** is off, and a take records none of it.

Recording between the locators, each lap you play in lands as a take of its own, stacked on the last. With **Loop takes** on *One take* (Record's double-click) there is one take instead: a lap you play in replaces it once it has played to the locator end point, or to the record range's end where one is set, and a lap you leave alone keeps it - as does a lap cut short by a Stop, a Pause or **Record** going off, so a note played as the song goes back round, just before you stop, does not replace the lap you played before it. With the **Loop** off, the locator end point stops the take there.

### A Native Instruments keyboard's buttons

On a KOMPLETE KONTROL M32 or A25, the keyboard's own **Play**, **Stop**, **Rec**, **Loop** and **Metro** do what the transport's buttons do: Play plays and pauses, Stop does what the **Stop** button does, Rec switches **Record**, Loop the transport's **Loop** and Metro the metronome. SIDbase reads them straight from the keyboard, with none of Native Instruments' software, and finds a keyboard plugged in while the editor runs within a couple of seconds. Its other buttons do nothing here yet, and other Native Instruments keyboards are not read yet. On Linux, if the editor's log says the keyboard cannot be opened, your user needs read access to its `/dev/hidraw` device - a udev rule for Native Instruments' vendor id, `17cc`.

## The position

A `mm:ss` clock, and the tick after it, between the voice readout and Raster.

The tick is the song's step unit; how many *frames* each tick lasts is the song tempo, set in Song settings or changed mid-song by a `TMP` command. At the default PAL frame rate a frame is about 19.95 ms.

The clock is the time from the start of the song to that tick as the player times it, every tempo and swing change on the way counted: the time a listener would have heard, not ticks times the starting tempo. Its digits keep their size whatever the **Text size** in Preferences.

With [Clock](preferences.md#clock) on **Bars** the box shows the playhead's bar, beat and step instead, as the ruler counts bars, with its time to the frame (`mm:ss:ff`) and the BPM it plays at there. It also shows the locator start, loop and end points after a green mark, red while the locators are off, and the record range's start and end after a red one.

**Click a place in the box to type another**: the playhead's, the locators' and the record range's in Bars, the tick in Time. `Enter` puts it there, `Esc` leaves it as it was.
- A place is bar, beat and step, such as `5.2.1`; what you leave out is the first, so `5` is the start of bar 5.
- A locator typed past another takes it along, as the ruler's menu does, and leaves the locators on or off.
- With no record range, typing its start makes one a bar long.

## Raster time

The rasterlines the player spends on the song a frame: the frame playing now, then the lowest, the mean and the highest over the stretch played since **Play** or a jump of the playhead. A PAL frame has 312 lines of 63 cycles. Stopped or paused, the numbers stay, so what a passage cost can still be read; the next **Play** starts a new stretch, and opening another song clears them. Point at them for the same numbers in cycles.

**Click the box** for a bar per frame played, the newest at the right and the tallest since Play filling the box, so the frames that cost more than those around them stand out, whatever share of the PAL frame they take. A spike keeps the box's scale after it has passed out of view, until the song is stopped and played again. Click it again for the numbers. The editor remembers which it was left on.

When the packer refuses the song, the box shows **CANNOT PLAY** in red: **Play** does not start it, and nothing can be exported. A song already playing goes on with the last version that packed, so no change made since is heard. Click it for the [Capacity](caps.md) page: which table is over and whose rows they are, or what else in the song the packer refuses. When something could not be read or written - a file, a folder, the song's recovery copy - the box reads **ERR**, with the status bar's code, before CANNOT PLAY: click it for the code's entry on the [Error messages](errors.md) page, which takes the message away from both. It also goes by itself once what failed works - a song opened after a file that would not open, a save after one that failed - while fixing a song that cannot play takes away only CANNOT PLAY. Whatever it shows, the box keeps its size.

## The help lens

The magnifying glass at the far right of the row, or `Shift`+`F12`. On, everything near the pointer is labelled with what it is, several things at once, so sweeping across a region explains it. The help *window* is in the **Help** menu, and on `F12`.

In the clip editor, a card also shows how its note, gate off, gate on, command or bend point looks in **Tracker**: the row it is stored on, as Tracker prints it, with the part that is that thing marked - a tie is the `T` riding its note, a glide the `G`. For what Tracker has no column for, a velocity or an automation lane event, the card tells you where it's kept instead.

## Merge

The two joined blocks, beside the help lens. Select clips on the timeline - `Shift`+click them, or `Shift`+drag a band around them - and **Merge** makes one clip of them: two or more clips of one voice that follow each other, with no other clip of that voice between them. A gap between them is kept, as empty steps. It shows only while the selection is one it can merge; the row keeps its room either way.

## Snap to grid

The magnet. On, **clip moves, clip resizes and `Ctrl`+click splits** land on the grid, and so does what you put down or move in the clip editor, the playhead put down on the timeline's ruler or the clip editor's, the locator points set or moved on the ruler, and the record range above it. The grid is the one you see: as you zoom out the lines thin from every step to the song's beats, then its bars, every other bar and so on - the beats and bars of its **Time signature** and **Ticks a beat** (**Song settings**), which the ruler numbers.

## Follow playback

The crosshair, right of the magnet. On, each view scrolls to keep the playhead in sight while the song plays; the DAW timeline follows the lead voice. In full on the [Follow modes](follow.md) page.

The clip editor has a Follow playback of its own, in its toolbar ([The toolbar](clips.md#the-toolbar) on the Clip editor page).

## The anchor

Right of Follow playback. On - as it ships - a voice's automation lane events go with what you move. A clip dragged on the timeline takes the events in the part of it that plays, onto the voice it goes to, as far as it goes; a note dragged in the clip editor takes the events on the steps it sounds, wherever the song plays them, and its clip's own commands on those steps too. An `Alt`+drag's copy takes a copy of them, and an event already where one lands gives way to it. The global lane's events stay where they are either way. The editor remembers it. It has no key as SIDbase ships: give it one in **Preferences > Keys**, or right-click it to **Learn MIDI**.

## The views

Between the anchor and Fill the window: Scopes, and while the instrument editor is open, Signal path and Frames view, which live in it. The row keeps their room while they are not there.

### Scopes

The per-voice oscilloscopes and the main output waveform. In the DAW view they ride a column in the timeline, one box per voice row, with the output wave along the bottom of the window; in Tracker they all move to a right-hand column.

Click the output wave for a spectrum of the three voices in their own colours; frequencies they share mix. Further clicks split each bar by voice, give each voice its own box, draw the voices as the curves of an FFT analyzer over the [FFT range](preferences.md#fft-range), where the bars reach 48 dB down, and bring back the wave. **detach**, at a spectrum's corner under the pointer, moves it to a window of its own, where a click changes the layout.

Per-voice capture runs regardless, for the track headers' level meters; only the main output's follows the button, and is skipped while stopped, so leaving it on costs nothing while nothing plays.

### Signal path

The chip's own stages for the selected instrument, at the foot of the instrument editor; switched on in Tracker, it opens the DAW view to show it.

It costs the audio callback a second publish per frame and keeps a replay chip continuously walking the retained history: a real cost while it is on.

### Frames view

The selected instrument's lanes frame by frame in the instrument editor, read off a run of its own note, the lane open in the lane view lit. **List** has a row per frame and a column per lane, a value printed where it changes. **Graph** has the lanes one under another along the frames, each step as wide as the frames it plays and a curve drawn as the value it gives the chip, so a step of one lane lines up with what the others play; the thin line over the Pitch steps is the pitch the chip plays, a vibrato or a slide included. Pointing at a frame puts the lane view's head on the step it plays, and pointing at a step in the lane view lights every frame it plays. In the graph `Ctrl`+wheel zooms, the wheel or a drag moves along, and a click on a lane opens it in the lane view. Switched on in Tracker, it opens the DAW view to show it.

## Fill the window

What you last clicked in - the timeline, a voice's header included, or the open pane under it - takes all of the room under the toolbar, and the other, the tab strip, the scopes and the output wave give theirs. The instrument editor keeps its piano keys. `Shift+F11` and **View > Fill the window** switch it too. Each page fills on its own. In the DAW view only; Tracker already has the window to itself.

- A maximised scope takes the room, whatever you last clicked in.
- With no pane open, the timeline takes it.
- A pane opened after your last click on the timeline takes the room.

## Editor mode

The view switch: the two notes, `C-3` over `D#3`, are Tracker, and the clips under a playhead are DAW. The position carries across. See the [Tracker view](retro.md) page.

The instrument editor opens from the **Instrument** tab under the timeline. In Tracker, **INSTRUMENTS** in the top right corner shows and hides the [table view](retro.md#the-table-view-right) beside the tracks, apart from that tab.

## Entry defaults and the voice readout

| Control | Meaning | Keys |
|---|---|---|
| **Oct** | The octave new notes take, 0 to 7. | `F5` / `F6` |
| **Instr** | The instrument new notes take, by number; point at it for its name. Click it for a list of the song's instruments to pick from, double-click it to type a number, or drag it to step through them. Clicking a row in the instrument list sets it too. | `F7` / `F8` |
| **Vib** | The vibrato the mod wheel's **vibrato stick** plays on your keys and writes into a take, shown as a Vibrato command's marker shows it: its period in frames and its swing in cents. Click it to set the rate, the depth and whether it follows the note, or take a `VIB`'s with **Copy to Vib** on its right-click menu in the clip editor. Kept with your MIDI settings, not with the song. See **mod** under [The piano keys along the bottom](instrument.md#the-piano-keys-along-the-bottom). |  |
| **Transp** | The transpose of the clips selected on the timeline, in semitones; dimmed with none selected. Set with several selected, it puts them all on that value, and it shows `--` while they differ. The clip editor's header has the same control for the open clip. |  |
| **V1 V2 V3** | The instrument each voice is sounding *right now*, in that voice's scope colour; `--` when the voice is silent. |  |

The instrument list shows the same, a dot per voice on the instrument's row. `F9` flashes every clip that sounds the open instrument.

Where the window is too narrow for the whole row on one line, the words go first: **Raster**, then **V1**, **V2** and **V3**, the numbers keeping their voices' colours - point at one for whose it is.

## The File, Edit, View and Help menus

In these menus, and in every other menu or list that pops up - a right-click menu, a picker - a right-click on an entry does what a click does.

### File

- **New Project** -- An empty song, from a window that asks its **BPM**, **Time signature** and **Resolution** - see *A new song's tempo*, below. `Enter` takes what it opens on: the default tempo.

- **New Instance** -- Another SIDbase beside this one, with a song of its own. Each keeps its own settings while it runs, and the next start has those of the one that changed them last.

- **Open**, **Save**, **Save As** -- the song as a `.sidbase` project: human-readable, diffable and mergeable, for working on a song together under ordinary version control.

- **Revert to Latest Save** -- The song as its file was last saved, with the mutes and solos saved in it. It is one step of the history, so `Ctrl`+`Z` brings your changes back.

- **Import...** -- A GoatTracker, SID Factory II or SID-Wizard song, through the **Import** page, where you set what its file cannot record before it becomes the open song.

- **Export...** -- The song as a `.sid` for SID players, with a manifest for a demo or a game if you want one; its audio as WAV or FLAC, the mix and stems of it; or its notes as a MIDI file for a DAW - see *Export* below.

- **Load instruments...** -- An instrument over the open one, from a `.sidins` file, a `.sidbase` song or a GoatTracker `.ins`; a file holding several opens a list to pick from - see [Instruments between songs](instrument.md#instruments-between-songs).

- **Save all instruments...** -- Every instrument of the song, to one `.sidins` file.

**The file window.** Each of these opens SIDbase's own file window. **Places** on the left lead to your home and its usual folders, the open song's folder, your file manager's bookmarks and the drives, and **Recent** to the folders you last picked files in. Click a part of the path at the top to go back to it, or click past it to type a path. A SIDbase song shows its title, author and release, with its length and instruments, beside the list before you open it, and **Load instruments from this song...** takes only its instruments, over the open one. **Play** there plays it from the start without opening it, pausing the open song: picking another song out plays that one, and **Stop**, closing the window or playing the open song ends it. `Backspace` goes up a folder.

Typing over the list opens a search box under it, holding what you typed, and picks out the first name that begins with it. Change the text and it finds again.
- With no name beginning with it, the first name holding it is picked.
- `Up` and `Down` pick the name it finds before or after; `Enter` opens the one picked.
- `Esc` closes the box, and the window after it. The box also goes after five seconds with nothing typed.

**Dropping files.** A file dropped on SIDbase's window opens as if picked here: a song opens, asking first to save the open one if it has changes; a GoatTracker, SID Factory II or SID-Wizard song goes to the **Import** page; and an instrument file loads over the open instrument. With the file window open to pick a file to open, a file dropped on it is taken as if picked there; a folder dropped on the file window is gone into, whatever it is open for.

New Project, Open, an import and closing the window ask first whether to save your changes - through Save As for a song with no file yet.

**A new song's tempo.** The C64 plays a song in frames, 50.12 a second on a PAL machine, so a tempo here is how many frames each tick lasts rather than a BPM. New Project's window works one out from the BPM you ask for, and its lower half shows the result in the **Song settings** page's terms, with the sum that makes the BPM: 60 x 50.12 frames a second / (frames a tick x ticks a quarter note).

- **BPM** counts quarter notes a minute, whatever the time signature, as a DAW does: in 6/8 the metronome clicks eighths, two to a BPM beat.
- **Resolution** is the note one tick is: at 1/16 a quarter note is four ticks, so 6 frames a tick is 125.31 BPM and 5 is 150.37.
- A BPM between those takes ticks one frame apart, put in the song's **Swing**: 120 at 1/16 is ticks of 6, 7, 6 and 6 frames. The pattern always repeats within one beat, so every beat lasts the same.
- Where that cannot reach the BPM either, the song needs **Multispeed**: the player called two or more times a frame, its raster time multiplied by the calls, and the ticks counted in calls. The window shows the calls it needs in red, and colours red every time signature and resolution that would need multispeed at that BPM. With **Multispeed** off, the BPM slider and the box beside it stop only on the BPMs the song can play without multispeed in that time signature and resolution, marked under the slider, and the BPM moves to the nearest of them.

The song keeps the settings, not the BPM: change any of them later on the **Song settings** page.

**Export.** **File > Export...** opens a window that writes the song out as another kind of file. What you set in it is saved with the song.

- **.sid** writes a **ready-to-play PSID** for SID players: a one-way export, so it never becomes the project file. Its title, author and release - what a SID player shows - and where it loads in memory and its zero page are there to change at the last minute; the rest of what it does is set on the **Export** page under the timeline. **Write a manifest beside it** adds a `.json` named as the `.sid`, for demo and game coders: where to call the player, where to set its volume, how to count the song's beats and bars as it plays, the addresses to read what each voice plays - its instrument, note, gate and the part of the song it is in - and the last value of each voice's **MARK** command.
- **Audio** writes WAV or FLAC: the mix, a file for each voice you light, and the instruments you light, together in one file or a file each. **Percussive** lights the instruments the drum view marks percussive, and only them. With a voice or an instrument muted or soloed, the window opens on what you hear: the voices and instruments you hear lit, and the mix left out, since it holds what you do not hear. A stem leaves out what it is not of the way the solo does, so ring modulation and sync from a voice left out still steer what plays. **Chip noise**, on, keeps in every file the sound the chip makes with no voice playing. Off, the chip also plays the song with every voice muted, and that noise track, in time with the music, is subtracted from the mix and each stem sample by sample: the mix comes out cleaner and the stems add up closer to it - on the chip they never quite add up to the mix. **Noise file** writes that noise track as a file of its own; mixed back into files exported with the noise subtracted, it gives them as the chip plays them. **Length** is the song to its last clip - or, with the locators on, from the locator start point to the locator end point, then as many more laps from the locator loop point as you ask; switch the locators off on the ruler to export the whole song. **Between locators** exports what lies between the locator start point and the locator end point once, the locators on or off, starting as the song does when played from the locator start point. Either way the locators come before **Last clip wins**: a locator end point past the song's last clip is played to in silence, as playback does there, rather than the song starting over at its last clip. **Tail** lets the chip ring on after the end. **Pace** plays the song at its own BPM - the tempo it plays at most, or with **Between locators** the tempo it plays at most between them, its tempo commands counted as they play - or at exactly the BPM you give, 128 rather than 125.3, for a DAW project. The notes land on that BPM's beats while the instruments keep near their speed in the song: each step is played over the whole number of frames nearest its length at that BPM, and those frames are stretched or squeezed by the part of a frame left over, so no pitch moves either. Where the song's tempo changes, each part keeps its tempo against the rest. The slider and the box beside it stop at the BPMs the song can be exported at, shown beside them. The fastest is where a step gets shorter than a frame, played over two frames of half a frame each, or sooner where the song stops fitting the player - a note delay, for one, needs its step to keep room for it. **Plays** renders the image the editor plays, or the `.sid`'s own, which plays the same notes on slightly different cycles. A WAV holds the song's [markers](daw.md#markers) as cue points, each where the file plays it, at every lap; a FLAC holds none.
- **MIDI** writes the song's notes as a `.mid` for a DAW: a track for each instrument the notes play, named as the instrument and set to a piano, for you to give it a sound there. Each note keeps the length it sounds here - a tie or a glide goes on from the note before it on that note's track, and a note with a note delay starts as late - and the bend lines, portamentos and glides go in as pitch bends, as the clip editor draws them. A track bending further than 2 semitones, the range every synth starts with, sets its range to fit, up to 48; a dive past that stops there. MIDI bends a whole track rather than one note, so where an instrument plays on two voices at once, the line of the note struck last bends both. The tempo is the song's own, beat by beat, so the file keeps time with an audio export of the song, and a swing moves the notes within the beat as a DAW's swing does. **The beat** is the time signature and the ticks a beat the file counts the song in - the song's own from Song settings unless you set others here, for the file alone: a song whose own beat does not fit its music shows an odd BPM in a DAW, and the window shows the BPM a DAW will read it at. **As the song** goes back to the song's own. **Arpeggios** writes an arpeggio **As written** - the note alone, its arpeggio left in its sound - **Note by note**, each step a note of its own as fast as the player steps it, up to 50 a second, on into the release, as loud as the note while the gate is up and then as the envelope falls, or **As chords**, the notes it steps through together for as long as its note sounds. An arpeggio is what an instrument's Arp lane loops on, or the one an ARP plays, and the steps its Pitch lane loops on; a fixed note, and the steps before the loop, shape the sound and are left out. What else makes an instrument's sound - its programs and its vibrato - stays in SIDbase. The file holds the song to its last clip, or with the locators on, from the locator start point to the locator end point, once.

A stem's file name adds what it is of. While the audio renders, **Stop** or `Esc` stops it with nothing written.

### Edit

- Undo, Redo, Flip and History -- the undo history, as [Undo](keyboard.md#undo) on the Keyboard page has it.

- **Copy**, **Cut**, **Paste** -- What their keys do, in the part of the window that has the keys.

- **Snap to grid** -- The same toggle as the magnet button.

- **Reset chip** -- A fresh emulated SID, for a voice whose track header reads **LFSR LOCKED**. Play and stop never reset the chip, so the voice's noise stays silent until this, or until its TEST bit is set - as an instrument with TEST on its first frame does.

- **Song settings...** -- Opens the **Song settings** page: the song's tempo, chip and player rules.
- **Preferences...** (`Ctrl`+`P`) -- Opens [Preferences](preferences.md) over the editor: its look, audio, MIDI and keys.

The **Capacity** page has its tab under the timeline, and the automation lanes are edited where they are drawn, on the timeline - see [Automation lanes](daw.md#automation-lanes).

### View

- **The pages** -- Each page stored, named by what it shows, with the key that shows it; the current page is marked. A click shows that page as it was stored - see *Pages* under [Everywhere](keyboard.md#everywhere) on the Keyboard page.

- **Shortcuts page...** -- Lists the ten keys, `Ctrl+1` to `Ctrl+9` and `Ctrl+0`, with the page each holds, at the pointer (`Ctrl+Shift+P`). A click on a key stores the window's layout there, over whatever it held; the **x** beside a key empties it. The pencil beside a key names its page. A page with no name goes by what it shows, and storing over a page keeps its name.

- **Fill the window** -- The current page fills the window, as the toolbar's Fill button does (`Shift+F11`).

- **Detach transport** -- The transport's buttons and the clock in a window of their own ([Transport](toolbar.md#transport)); chosen again, back on the toolbar.

- **Signal Path** -- The [signal path](signal.md) in a window of its own, on any page; chosen again, closed.

- **Spectrum** -- The [spectrum](toolbar.md#scopes) in a window of its own; chosen again, closed.

- **Back / Forward** -- Through the pages visited, each as you left it, as `Alt+Left` and `Alt+Right` do.

- **Restore default pages** -- Puts the three pages that ship back as they ship, and the current one with them; what you stored on the other keys stays.

### Help

- **Help** -- Opens this window, on the page for whatever panel you have in front of you; with the Tracker cursor on a command column it shows the [Commands](commands.md) page unasked. `F12` opens and closes it.
