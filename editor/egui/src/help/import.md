# Import

**File > Import...** brings in a GoatTracker `.sng`, a SID Factory II `.sf2` or a SID-Wizard `.swm` song, or the notes of a MIDI file `.mid`. Picking the song opens this page on it, and nothing is imported until you press **Import**, so first set what the song's file cannot record.

## Before the import

The page asks for what the song cannot say:

- **Subtune** - which one to bring in, where the song holds more than one.
- **Multispeed** (GoatTracker) - how many times a frame the song was made to play. Only GTUltra's files record it. A SID-Wizard song always records its speed.

A **MIDI file** shows its parts - each track's notes on one channel - at the tempo it plays at longest:

- **V1**, **V2** and **V3** give each voice its part, each part on an instrument of its own named as the part. The first three parts start on the three voices; with fewer parts, the voices left go to the part that sounds the most notes at once.
- **A part given two or three voices is split over them**, sharing its instrument: its top line on the first voice, its bottom line on the last, each line keeping to its voice as it moves, and a voice its lines leave empty last. Where the part sounds more notes at once than it has voices, the outer ones are kept - the top, then the bottom, then inwards - and the rest are **Left out**, or join the voice nearest them as an **Arpeggio**.
- Where a part strikes notes together, choose what the chord becomes: its **Top note**, its **Lowest note**, or an **Arpeggio** - its lowest note with an ARP of the chord, each chord an arpeggio of its own in the chord library, named by its notes' distances from its lowest. Beside **Arpeggio** is how many frames each of its steps is held. As an arpeggio, a chord is every note sounding where a note is struck, so a voice moving under held notes changes the chord they make. A note struck while the last still sounds takes over from it.
- **Grid** is a step's note value: each note goes to the nearer of the two steps around it. Two notes the grid puts on one step that were not struck together keep their order: the later goes on the next step if that is free, and is left out if not.
- **Bend range** is how far the pitch wheel bent where the file was made, for parts whose file does not say: the wheel comes in as BND dots, fitted as a recorded take's are.
- **Start** at the bar of the first note leaves out the empty bars a file exported from the middle of a project starts with.

A MIDI file comes back with the settings it was last imported with, until SIDbase is closed or the file's parts change.

The song plays at the file's tempo as a new song's window would set it, in the file's time signature with the grid's ticks a beat. Velocity, the other controllers and program changes do not come across.

**Import** replaces the open song. A song SIDbase cannot import, a two-SID song say, is refused here with the reason, before anything is touched. A GoatTracker song's title and author become the export title and author.

## After it

The imported song is saved with where it came from: the song file, its tracker, the subtune and multispeed it was imported with, and the date and time of the import. While it is open this page shows them, and whether the song file has been saved since - when importing again brings its changes in. **Import again...** puts the song back on the page with the same settings, to change any of them before pressing **Import**.

An instrument the song plays in more than one way, with another chord, vibrato or table position, comes in once for each, with what is different after its name, as in `BASS+ch02`.

Under them is what does not play as it does in its own tracker, in that tracker's terms and with how many times the song has each: **Did not come across** for what SIDbase dropped - a GoatTracker 7XY, say, which sets the waveform from a pattern row - and **Came across differently** for what it plays another way. The song keeps this list with the rest of its record.
