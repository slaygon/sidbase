# Error messages

When an edit does something other than what you asked, or nothing, the **status bar** at the foot of the window says why: a code, then a line about this case. It stays until you click it or a newer one takes its place; clicking it opens this page at the code's entry, lit. Its **x** clears the raster box's **ERR** too.

A failure to read or write - the F codes, R02, R03, T02 and T03 - shows in the raster box at the top of the window too, as **ERR** and its code, and a click there does the same. It also goes by itself once what failed works: F01, F04 and F06 when a song or another file is opened, imported, dropped or loaded; F07 when the song is saved; F02 when instruments are saved; F03, F05 and F08 when an export is written; F09 when keys load, F10 when they are saved; R03 when the recovery copy is written again; T03 when the take logs' folder opens. A take log written says T01 in place of T02.

## Commands

### C01 Slot occupied

A clip's step holds one command, and an automation lane's tick one event. On a step that holds one, the list a note's socket opens says **Slot occupied**: what you pick replaces the command there.

For a second command on the step, put it on another row of the command lane - **Voice lane**, the voice's automation lane, or **Global lane**, the song's - as long as the two do not compete ([C02](errors.md#c02-commands-compete)). **Add command...** on several notes does that for you with **Keep what is there** lit, and C01 then counts the notes it found no room for: their lane has an event on that tick already, or takes no such command.

### C02 Commands compete

Two commands that set the same thing on the same step **compete**: the player runs both, and only the one it runs last is heard. The other is data, and time every frame, spent on nothing, so the editor will not put one down where it would compete. The message shows the command already there, where it is, and what both would set:

- the tempo - **TMP** and **SWG**
- the volume - **VOL**
- the filter's cutoff - **CTO**
- the filter's routing - **FLT** and **FRT**
- the filter program - **RPT**'s filter program, and an **FLT** whose p1 is 0, which stops it
- the voice's mark - **MRK**
- the attack and decay - **ADS** and **AD.**
- the sustain and release - **ADS**, **SR.** and the **velocity** of a note struck on the step
- the voice's one effect - **FX.**, **VIB**, **VBC** and a bend point
- the waveform program, and the pulse program - **RPT**'s
- the voice's arpeggio - **ARP**
- one of the switches for how the voice's notes start - **NST**

The tempo, the volume and the filter are the song's, so they compete across the voices and with the global automation lane; the rest are a voice's own and compete only on that voice: in its clips, on its automation lane (the **Voice lane** row) and with its notes.

Put one on another step, or remove it. A pair already in a song - a clip moved under an automation lane's event, say, or a song imported so - is drawn in the warning colour, both commands, and its hover shows which one the player keeps. On a step the player runs voice 1, then 2, then 3, and on a voice a note's velocity first, as the note starts, then the global lane's event (it runs on voice 1), then the voice's automation lane's, then its clip's command.

### C03 Cutoff jump wraps

With **Cutoff Offset** on in **Song settings**, a **CTO** on a note's own step offsets the note's cutoff curve, and here the offset pushes one of the curve's jumps past the end of the range, so it wraps (see [8-bit basics](eightbit.md)): a jump meant to close the filter opens it, or the other way round. The message gives the command's voice, tick and value, the instrument, the jump and where it lands now, and how many more commands in the song do the same.

The song plays it wrapped. To keep the jump in range, give the command a value nearer where the instrument's filter program starts, or move the jump in the program.

### C04 No vibrato curve

A **VBC** enters one of the song's vibrato curves, and this song has none - a new song has none at all. So the command lists show `VBC` dimmed, and typing its code in Tracker's **cmd type** column says C04 and leaves the step as it was.

Give an instrument a vibrato curve first - **Curve** or **Generator** in its **VIBRATO** panel - and a new `VBC` starts on it. A `VBC` already in a song that enters no curve stops the song playing, as the [Capacity](caps.md) page says: set its **curve**, or remove it.

## Automation lanes

### L01 Tick taken

An automation lane holds one event a tick, whichever automation track it is on: two on one tick cannot be exported. An event dragged onto a tick that holds one stops where it last could, and a taken tick typed into an event's box is refused, the event keeping its tick.

### L02 No free tick

A double-click on an automation track puts a new event on the tick under the pointer or, where that holds one, on the next free tick up to 64 ticks on. Here all of them hold one, so nothing was added: double-click further along, or move some events.

### L03 Placed at the next free tick

The tick double-clicked holds an event already, so the new one went on the next free tick, which the message shows.

### L04 Not moved to the other row

In the clip editor, a command dragged from the **CMD** row onto the **Voice lane** row goes onto the voice's automation lane wherever the song plays its step, and runs there as the step's second command, as it ran in the clip; an event dragged the other way goes into the clip only where every place the song plays its step has the same event, so nothing anywhere starts or stops playing it. This one cannot: the voice's automation lane takes no such command (it takes **MRK**, **ADS**, **AD.**, **SR.**, **CTO**, **FX.**, **RPT**, **VIB**, **ARP** and **NST**); a clip on top covers the step, so it does not play here; the lane has an event already where the song plays the step elsewhere; or the clip plays the step somewhere its lane has no such event. The marks stay where they last could be.

### L05 Not on this lane

A command typed into an automation lane's column in **Tracker** that the lane does not take. A voice's lane takes **MRK**, **ADS**, **AD.**, **SR.**, **CTO**, **FX.**, **RPT**, **VIB**, **ARP** and **NST**; the global lane **TMP**, **VOL**, **FLT**, **SWG** and **CTO**. The cell stays as it was: put the command in the clip's command column, or on the lane that takes it.

## Velocity

### V01 No velocity here

A velocity belongs to a note, on the step it is struck. A tied note takes none - it is carried on, not struck - nor does a gliding one, whose glide byte is its rate, or a step no note starts on. Double-click the **Velocity** row under the step a note starts on.

## Bend points

A bend point put on a note first turns the note's slides into points - its portamentos, its tone portamentos and the glide they leave from - which sound as before, with three differences: a tone portamento that reaches its note partway through a step ends on the nearer step; after it lands the instrument's own vibrato plays, as after any bend line, where the tone portamento held the note straight; and a slide whose end point goes on the step before what stops it arrives a step early ([B03](errors.md#b03-slide-stays-as-it-is)).

### B02 Slides being measured

The editor learns where each of the song's slides goes by playing the song, a moment after each change, and turns one into points only once it knows. Click again shortly.

### B03 Slide stays as it is

A slide turns into bend points only where the points, stored once, play it the same everywhere the song plays its steps. Its end point goes on the step the slide ends on, in place of the **FX.** that stops it. A step holds one command and a point is one, so another command on that step moves to the voice's automation lane on the same step - the **Voice lane** row - and plays as it did. Where it cannot move, or what stops the slide leaves no room for a point on its step - a Vibrato command, a tie whose step sets a Vibrato or starts a slide of its own, or something the voice's automation lane runs there - the point goes on the step before, and the slide arrives a step early. The message gives the reason, one of these:

- **its end falls on a step that also plays where the slide does not arrive** - the step is in a pattern the song plays more than once, and a point there would bend them all; the message shows the other places.
- **the step it ends on holds another command** - one an automation lane cannot hold, or the voice's lane or the song's global lane holds something on that step already; and the step before is the slide's own, or holds such a command too.
- **it runs into a tied note** - the tie keeps the slide going past it, which points cannot say; or the tie's step stops the slide, and the step before cannot take the point.
- **it runs into a Vibrato command**, or **its voice's automation lane stops it** - and the step before cannot take the point.
- **it is still sliding when the song ends** - there is no step for its end point.
- **it wraps the frequency register**, or **slides across half of it**.

A clip and a tick in the message are the step it is about. The slide plays as before; change it or remove it with its **FX.** mark.

### B04 Bends stop the vibrato

A take recorded with the pitch wheel bends notes whose instrument has a vibrato of its own, and the song's **Layered pitch** is off (Song settings, **Player options**). So a bend line takes the voice's one effect while it runs: the vibrato stops for each line and comes back once it lands, though you heard it go on under the bend as you played. With **Layered pitch** on, the vibrato carries on under every bend line, at the cost of some player time each frame.

### B05 Bends thinned to fit

A take's bends become dots that keep each bend line within a **tolerance** of what you played, and every bend line needs room in the song's own tables. Here the dots would have taken more room than those tables hold, so the take's bends got fewer dots, their lines further from what you played - the message gives how many cents - or, where even that was too much, none at all. The notes are in the take either way. Pick a bend's dots and set its **Tolerance** lower to follow what you played more closely where it matters, or take out bends elsewhere in the song to make room. Switching **Record** on asks first when the song has room for fewer than 32 more bend lines.

## Instruments

### I01 Nothing pasted

`Ctrl`+`V` over the instrument list puts the clipboard's instrument over the open one; several open a list to pick from. Here nothing changed, for one of these reasons:

- **the text stops before the instrument does** - an instrument's text runs from its first `{` to its last `}`, and this one ends early: a chat that cut the post short, or a copy that missed its last lines. Copy it again, whole.
- **neither an instrument file, a song nor a GoatTracker instrument** - the clipboard holds other text, or an instrument's with its start missing.
- **an instrument file from a newer build** - this SIDbase cannot read it.
- **a damaged instrument file** - the text is whole, but something in it is not what an instrument holds; the message says why.

Any other message is what the song or this build cannot take in that instrument, in its own words.

### I02 A dot joins the line

A dot removed from a curve - with `Delete`, a double-click, or **Remove** in its menu - leaves a straight line from the dot before it to the dot after; several removed together leave one line across them all. A ramp holds 250 frames at most, so a longer line is two ramps or more at the same slope, joined by a dot on the line. What you hear is the straight line all the same.

The joining dot drags like any other, but removing it leaves the same line in the same pieces, so it stays.

## Pages

### P01 No page on this key

`Ctrl`+`1` to `Ctrl`+`9` and `Ctrl`+`0` each bring back the page stored on that key, and this key holds none. As the editor ships, 1 holds the instrument editor, 2 the clip editor and 3 live clips. To store a page, set up the screen as you want it, open the shortcuts page - **View > Shortcuts page...**, or `Ctrl`+`Shift`+`P` - and click the key.

## Take logs

With **Take logs** on (**Preferences > MIDI**), each take writes a log of every key, pitch wheel and knob move from your controllers, as it came: a file for studying a take, never part of the song.

### T01 Take log kept

The take wrote its log under the name the message gives: `take-`, the date and time the take began, and `.json`. Logs are kept in the **takes** folder beside the editor's MIDI settings - `%APPDATA%\sidbase\takes` on Windows, `~/.config/sidbase/takes` on a Mac and on Linux - which **Show take logs**, beside the **Take logs** switch, opens.

### T02 Take log not written

Whatever became of the take, its log could not be written - most often a folder the editor may not write to, or a full disk.

### T03 Take logs not shown

**Show take logs** could not open the folder in the system's file manager. Its path is shown under the button, to find it by hand.

## Arp mode

A voice with its **A** lit plays the keys it takes as an arpeggio: live, and into a take with **Record**, which writes each chord as an **ARP** on its lowest note.

### M01 Take kept without arpeggios

The take was on a voice in [Arp mode](daw.md#the-three-voice-tracks), and this song's **Arpeggio lane** is off (Song settings, **Player options**), so an ARP in the song would play nothing: the take kept the first note of each chord, in its place. Set **Arpeggio lane** to **On** and record again to keep the arpeggios. Playing along in Arp mode sounds as an arpeggio either way.

## Recovery copies

While the song has unsaved changes, SIDbase keeps a copy of it in the **recover** folder beside the editor's MIDI settings - `%APPDATA%\sidbase\recover` on Windows, `~/.config/sidbase/recover` on a Mac and on Linux. The copy is brought up to date after each change you could undo, at most once a minute; a mute or a solo goes in with the next change. Nothing is written while you record - counting in and waiting for the record range included - so the disk stays out of a take's way; the copy follows once you stop, take and all. Saving the song removes the copy, and so does closing SIDbase once its question about the changes is answered. If SIDbase closes any other way - a crash, or the computer going down - the copy stays, and SIDbase opens that song at its next start.

### R01 Song restored

SIDbase closed without saving the song, and has opened it again as it was at the copy's last update, at the time the message gives: at most the last minute of work is missing. It opens in place of the song SIDbase starts with, its changes unsaved: **Save** writes it to the file it came from, or asks where if it never had one. Where more than one song was left - two SIDbase windows that both went down - each start opens the newest of those still there.

### R02 Song not restored

SIDbase found a recovery copy of a song and could not open it - most often one kept by a newer SIDbase. The song stays in the folder the message shows, and SIDbase tries again at its next start: open it with **File > Open** in the SIDbase it came from, or move it out of the folder.

### R03 Song not kept

The recovery copy could not be written - most often a folder the editor may not write to, or a full disk. Until one is written again, a crash would take the changes since the last copy with it: save the song.

## Keys

Every action's keys are in **Preferences > Keys**, where **Listen** on a row takes the next key you press as that row's own.

### K01 Key moved

The key you listened onto an action was another action's in the same view, where both would hear it, so it moved: it now sets off the action you listened it onto, and the message shows which one it was taken from. To give that one a key of its own, listen one onto it in **Preferences > Keys**; its right-click menu also puts back the keys it ships with. Actions read in different places can share a key: Up moves the clip editor's notes, steps the timeline's voices and moves Tracker's cursor.

### K02 No clip to play

**Play the clip** (`F3` as SIDbase ships) plays a clip round and round, and there was none to play: none open in the clip editor, none selected on the timeline, and none under the playhead on the voice you last clicked - in Tracker, none under the cursor. Click a clip, or open one, and press it again.

### K03 No record range to play

**Play the record range** (`Shift+F3` as SIDbase ships) plays the record range round and round, and the song has none. Shift+drag in the strip above the ruler to draw one, and press it again.

## Files

What became of a file picked in the file window, or dropped on SIDbase's window. None of these changes the song, and a file that could not be written is most often in a folder SIDbase may not write to, or on a full disk.

### F01 Instruments not loaded

**File > Load instruments...**, a row's **Load from file...**, **Load instruments from this song...** in the file window, or an instrument file dropped on the window could not load: a file that could not be read, one that holds no instrument SIDbase knows, or an instrument the song cannot take where it would go.

### F02 Instruments not saved

**Save to file...** or **File > Save all instruments...** could not write the file.

### F03 Song not exported

**File > Export...** could not make the `.sid`, or its manifest: the song does not fit the player as the **Export** page sets it up, or the file could not be written.

### F04 Not a file SIDbase opens

The file dropped on the window is not one SIDbase opens. A song (`.sidbase`) opens, asking first to save the open one if it has changes; a GoatTracker, SID Factory II or SID-Wizard song (`.sng`, `.sf2`, `.swm`) goes to the **Import** page; an instrument file (`.sidins` or GoatTracker's `.ins`) loads over the open instrument; a keys file (`.sidkeys`) puts its keys in place of yours. With the file window open, a file dropped goes to the window, so it must be a kind the window offers, and the window must be open to pick a file to open, not one to save to.

### F05 Audio not exported

**File > Export...** could not write the song's audio: the song does not play, or a file could not be written. Nothing half-written is left behind, and files of the same names already there are as they were.

### F06 Song not opened

The song picked, dropped on the window, or gone back to with **File > Revert to Latest Save** could not be opened: a file that could not be read, one that is not a SIDbase song, or one saved by a newer SIDbase. A revert that could not open its file leaves the song as it was.

### F07 Song not saved

**Save**, **Save As**, or **Save** in the question before a song is replaced, could not write the song. The song is still unsaved, and nothing that waited on the save went ahead: save it somewhere else before closing or opening another.

### F08 MIDI file not exported

**File > Export...** could not write the song's MIDI file: the song does not play - the file takes its tempo and its slides from the player - or the file could not be written.

### F09 Keys not loaded

**Load keys...**, on the **Keys** page of **Preferences**, or a `.sidkeys` file dropped on the window, could not load: a file that could not be read, or one that is not a keys file - **Save keys...** starts each with the line `SIDbase keys`. Your keys are as they were.

### F10 Keys not saved

**Save keys...** could not write the file.

## Clip list

The **Clip list** tab under the timeline lists every clip the song holds, those the timeline plays and those kept off it.

### A01 Clip not on the timeline

A clip kept off the timeline - a Duplicate made in the clip list, or a clip whose last place was deleted - has no place to be played from, so the clip editor cannot open it. Drag it from the clip list onto a voice on the timeline, then double-click it, in the list or on the timeline.

### A02 No room for another clip

A copy of a clip - **Copy after it**, `Ctrl`+`D`, or an `Alt`+`Shift`+drag - gets notes of its own, and a song holds the notes of 256 clips at most: this one holds 256, or has too little room left for every clip the copy would make, so none was made. A **linked copy** - **Linked copy after it**, `Ctrl`+`Shift`+`D`, or an `Alt`+drag - plays the notes of the clip it copies and needs no room of its own.

### A03 Clips not pasted

Clips copied in another song, or sent to you as text, could not be pasted, and nothing was: the song has no room for the instruments they play (a song holds 64), for their notes (the notes of 256 clips), or for the curves, arpeggios and speed-table rows their commands use; or the text was cut short on its way - its last lines missing - or copied from a newer SIDbase. A plain **Copy** (`Ctrl`+`C`) brings no instruments, so where there is no room for them, copy the clips that way.

## Audio output

The device the editor plays through is picked under **Preferences > Audio > Device**.

### D01 Output device not found

The device picked under **Device** was not there when the editor opened it - unplugged, switched off, or named differently by the computer now - so the system's default output plays instead. Plugged in or switched on, the device plays again, stopping the song. The message goes by itself once the device plays.

### D02 Nothing plays

No output could be opened - most often a device another program holds for itself, or one the audio system will not run at the editor's settings. Nothing plays until another is picked under **Preferences > Audio > Device**: **System default**, or the same device again once it is free. The message goes by itself once a device plays.

### D03 Interface driver not opened

The interface driver picked under **Device** did not open, so Windows audio plays instead. Most often its interface is switched off or unplugged, or another program holds the driver: many take one program at a time. Pick it again under **Device** once it is ready. The message goes by itself once the driver plays.

### D04 Interface driver closed SIDbase

An interface driver runs inside SIDbase, so a fault in the driver can close SIDbase as well. The one in the message was being opened when SIDbase closed, so SIDbase has started on Windows audio instead of running into it again. Pick it again under **Device** to give it another try. If it closes SIDbase again, its maker may have a newer version.

The message also appears when a driver does not answer at all. Nothing plays then until you start SIDbase again, which it does on Windows audio.

### D05 USBSID-Pico not playing

The board picked under **Preferences > USBSID-Pico > Plays on** did not play, or stopped, so the emulated chip plays; the reason follows the code. Most often the board is unplugged, or another program is using it - a player, or the board's configuration page in a browser. Pick its SID again to give it another try. The message goes by itself once the board plays.

A board whose firmware has just been updated, or whose chips have been changed, waits for them to be confirmed in its own configuration tool and plays nothing until then. Confirming sets the voltage each socket gets, so SIDbase leaves it to that tool.

On Linux the system has to let you use the board: a file in `/etc/udev/rules.d/` - `69-usbsid.rules`, say - holding this line does it, once the board is plugged in again.

    SUBSYSTEM=="usb", ATTR{idVendor}=="cafe", ATTR{idProduct}=="4011", TAG+="uaccess"

## New Instance

### N01 New instance not started

**File > New Instance** could not start another SIDbase, most often because its program has been moved or replaced since this one started.

## Graphics

### G01 Drawing in software

SIDbase is drawing its window on the processor alone, without the graphics card. On Linux this happens when:
- the card's OpenGL driver did not start, and SIDbase started again in software;
- the system's OpenGL has no driver for the card, as on a remote desktop or in a virtual machine;
- `LIBGL_ALWAYS_SOFTWARE` is set.

Everything works, but drawing takes far more of the processor: a large window can keep several cores busy while SIDbase has the focus, and a slower computer draws fewer frames a second. A smaller window costs less.

To draw on the card, install its OpenGL driver: on most Linux systems Mesa's, which Debian and Ubuntu have in the package `libgl1-mesa-dri`, or else the card maker's own. SIDbase draws on the card again by itself once the driver starts.
