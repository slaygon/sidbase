# Export

The **Export** tab under the timeline: how this song is written out as a `.sid`, which
**File > Export...** writes. Everything on it is saved with the song, and each change is one undo
step.

The **Help** switch in the page's header takes this help away, and the Song settings page's and
Preferences' with it. Where the page is too narrow for this help beside the settings, it's in the help window
(`F12`).

None of it changes what the song says: the chip gets the same registers whatever is chosen here.
What moves is the file's size, where it sits in memory and the player's cycles. The red line at
the top of the page is the packer refusing the song, as on the Song settings and Capacity pages.

## The file

The three text fields a SID player shows, 31 characters each. SID players know only the letters of
Western European languages: most other Latin letters go in without their accent, and any other
character as a question mark.

### Title

The `.sid`'s name field. An empty title takes the song's file name when the song is saved under
one; left empty, it is the name of the file you export to.

### Author

The `.sid`'s author field.

### Released

The `.sid`'s released field: a year and a publisher.

## Layout

The export is one block - the player, the song data and the player's working memory, with no
alignment padding: about a tenth smaller than the page-aligned image the preview plays, and one
region for a demo or a game to keep clear instead of two. It writes the same registers on
slightly different cycles, which changes a note's level no more than loading the player at
another address does.

The song's first step comes a frame or two after the player's first call: the first notes' hard
restart runs there.

Under these settings the page shows roughly how many bytes the export comes to, and the memory
it occupies.

### Placement search

Bytes the export may spend finding the placement with the lowest peak rastertime. Packing into one
block can cost a few cycles a frame, up to some thirty on a peak frame; 16 gives back nearly all of
that for about 4 bytes on a typical song. 0 takes the first placement that fits. More is slower - seconds
at 64 - and rarely finds more.

### Load address

In hex; empty is `$0800`, the preview's own address. An address the song does not fit at is
refused, with the addresses it does fit at. The song has to keep clear of three areas: a SID
player will not load a file that touches `$0000-$03ff` or `$d000` and up, and it keeps BASIC's ROM
at `$a000-$bfff`.

### Zero page

The first of the player's two zero-page bytes, `$02` to `$fe`. Leaving it empty sets it to
`$fc/$fd`.

## Packing scheme

These trade bytes for cycles and back. The preview packs by them too, so what you hear is what
exports.

### Generate the frequency table

The file holds zeros where the note table goes, and 117 bytes of code after the song build the
table there when the song starts, for a few thousand cycles. Nothing else moves, so the song plays
on the same cycles as with the table.

The code makes the file 117 bytes bigger. Crunched for a demo or a game it is about 60 bytes
smaller, as the zeros pack to almost nothing and the code, like the notes it replaces, hardly at
all.

Once the song has started, the code's bytes are free for other use, as long as every later start
goes to the address the manifest gives as `subsequent_init`.

The table it builds is GoatTracker's as it is, so a song on SidFactory2's (**Frequency table**, in
Song settings) or a tuned one (**Tuning**, under it) is refused rather than exported in the wrong
tuning.

### Fold commands into instruments

A command on a note step becomes a variant of the instrument instead of a row in the 64-row
command table: instruments spent to spare command rows, which lets a song with many commands pack
at all.

### Stagger clip boundaries

Where all three voices reach a clip boundary on the same tick and three notes start together, one
voice's first event moves into the clip before it: around 2% off the song's worst frame, the chip
getting the same registers.

### Stagger the gatetimers

Hard-restart leads of 2, 3 and 4 frames for the three voices rather than one shared lead, so their
windows do not land on one frame: cycles off the worst frame.

## Low rastertime

The player keeps a set of rules so a song sounds like the tracker it came from, and each costs
cycles. This gives the cycles back, and the fidelity with them.

### Low rastertime

Switches off, together: GoatTracker's pulse skip on a tick's gatetimer frame (+18 cycles a frame)
and its full effect order on the fetch frame (up to +49 on a peak frame); SidFactory2's
gate-on-the-next-frame (21 cycles a frame) and its pulse walk on the fetch frame (+9); SID-Wizard's
gate change on the tick and its frame's wait before a tied or sliding note's pitch; the effects on a
tick's own frame, both of theirs; the pulse hold of [HR window](settings.md#hr-window) at *Pulse
held*; a cutoff curve's three low bits, which **Cutoff curves** at *11 bits*
sends (about 20 cycles a frame); and the per-program filter routing of the filter rule *Any voice,
routing per program*.

Not switched off: what the song's own data needs - note-relative rates, the instrument's filter
routing, the command escape - since that is what the song says, not what it pays.

## What is left out

Only what the song plays is exported. An instrument no note uses, a clip no voice arranges, the
steps outside a clip's window, and any command on those stay in the song file and never reach the
`.sid`, so experiments can stay in a song, and there is no "remove unused" switch. The same holds
for the preview: what you set aside cannot change what you hear.

With the locators on, they decide what the export plays, whatever **Last clip wins** is set to: it
starts at the locator start point, plays to the locator end point and goes back to the locator loop
point, every voice together. What lies before the locator start point or past the locator end point
is left out, and the export sounds as the editor does when you play from the locator start point.
Otherwise it plays the whole song.
