# Capacity

The **Capacity** tab under the timeline opens this page. Only the **Unused** rows' **Clean** changes the song.

The packed song keeps its programs in a few shared tables, each with a limit the player's cursors
set - a pool cursor is one byte and counts from 1, so a table stops at 255. When a song needs more
than a table holds, the packer refuses it: the preview keeps playing the last version that built, and
the reason shows in red at the top of this page and of the Song settings page.

* **Tables** - each capped table's fill against its cap, the bar's full width, so a table over it
  draws past the end. `records` is a **soft** budget: the packing scheme is built around 64 of
  them, and the packer does not refuse a song for passing it.
* **What fills it** - everything in the selected table. A program table (`wave`, `pulse`, `vib`,
  `filt`, `arp`) lists every placement, biggest first, with every instrument that owns it and its
  share of the table. The others list what fills them by where the song plays it: each sequence
  with the clips that play it, each command row as Tracker prints it with how many times and where it
  is used, each voice's orderlist with its sequences and transpose changes, and each swing program
  with the `TMP` or `SWG` that refers to it, the first being the song's own tempo.
* **The command rows** are a table that a click on a heading sorts by its column, a second click
  the other way round. **Command** sorts by the command and then its operands.

Every name is a link: an instrument opens on the **Instrument** page at the lane that fills the
table, a clip in the clip editor, the song's own tempo in **Song settings**, and `Alt`+`Left` comes back.
Side by side, it opens on the other side from this page, and both stay.

## Command rows past 64

The song refers to its first 64 command rows with one byte each time it uses one. The 65th row
extends the table to 255 rows, and a row past 64 takes two bytes a use:

| Command rows | Bytes | Cycles |
|---|---|---|
| The player, from the 65th row on | +14 to +31 | - |
| Each use of a row past 64 | +1 | about +10 |
| Each use of a row up to 64 | - | +2 |

On the SidFactory2 origin the player also spends 1 or 2 cycles more a voice, once a tick.

Sorting the table by **Command** puts rows that are nearly alike side by side, and making them one
keeps a song under 64.

## Unused

The packed song leaves out what nothing plays, but the song keeps it while you work, and it counts
against what a song can hold. Each row's **Clean** takes it out:

* **clip patterns** - the patterns neither the timeline nor the clip list has, which a merge, a
  delete or a copy can leave behind. A song holds 256.
* **instruments** - those no note plays, except the open one, the toolbar's **Instr** and a
  voice's own. The instruments after each move up the list. A song holds 64.
* **programs** - the curves and stepped programs no instrument and no command uses. Named
  arpeggios, the chord library, stay. An ARP, RPT or VBC can only refer to one of the first 255.
* **speed table** - the entries no glide and no `FX.` refers to.

A pattern taken out can leave an instrument unplayed, and an instrument its programs, so clean from
the top.

## Why a row can show several instruments

Programs are stored **once**: instruments whose wave programs come out identical share one window
in the table, so a row showing four instruments is one program, and shortening it frees its rows
once, not four times. A row showing none was placed by a command (an `8XY` re-point, a vibrato or
cutoff an opcode points at) and belongs to no instrument.

## The merged wave table

In practice the wave table is the one songs hit. It is not the wave lane as drawn: the pitch and
wave lanes are ONE walker in the packed player, so the packer stores the two unrolled over the
window where they line up again. Lengths that share no factor multiply - 13 rows against 20 is a
260-row program from one instrument - but the unrolled program **stops as soon as it settles**,
so a long lane does not always cost its whole window.

Under its owners, each wave program gives the reason it couldn't share, as *The waveform lane of
03: Bass under another pitch lane (an arpeggio variant).* or *13 pitch steps against 20 waveform
steps merge over 260 rows.* The lane names in it open those lanes.

For a song over the cap, in the order worth trying:

* **An arpeggio is a pitch lane, so an instrument played with four arpeggios is four programs**
  even where all four share one wave lane. Each is marked an arpeggio variant, and giving up one
  (instrument, arpeggio) pair is often the edit that frees the most.
* **Two instruments with identical programs cost one.** A row showing several already shares;
  make two instruments' lanes identical and they share too.
* **Lengths that share a factor** cost less than lengths that do not - but only where the program
  runs the whole window; where it settles early, shortening a lane changes nothing.
