# Keys

**Preferences > Keys** lists, by section - the transport, play-along, editing, the views - everything a key or a MIDI control can do, with each action's keys and MIDI binding. None of it belongs to the song: it is kept in your config folder, the keys in `sidbase/keys.txt` and the MIDI in `sidbase/midi.txt`. Keys show as your keyboard prints them, and on a Mac Control, Option, Shift and Command as the signs its menus use.

## Listen

Each row starts with a **Listen** dot, the transport's Record mark. Click it and the row waits for a key, or for a key, a button or a knob on a MIDI controller. A key is added to the row's keys - an action takes any number - and one it has already changes nothing. A MIDI control is bound on the controller you moved, as **Learn MIDI** binds it, and the row keeps its keys. `Esc`, the dot again, or leaving Keys stops the wait.

On a Mac, `Control` is a key of its own beside `Cmd`, so a row can take `Control` + `Left` as well as `Cmd` + `Left`. macOS keeps `Control` with the arrow keys for its desktops and Mission Control: a Listen hears them once they are switched off under **System Settings > Keyboard > Keyboard Shortcuts > Mission Control**.

A key can act in one place or several: Space plays everywhere, while Up moves the clip editor's notes, the timeline to the voice above, the instrument editor to the instrument above and Tracker's cursor up - four actions, each where it is read. So a key listened onto an action leaves any other action that would hear it in the same place ([K01](errors.md#k01-key-moved)) - except a note key, which an action and a note keep together ([The note keys](input.md#the-note-keys), below).

The rows that turn a value - **Oct**, **Instr**, the **Envelope** knobs and the **Vibrato** knobs - listen for a knob, fader or wheel, which turns them over their whole range. The note keys listen for a key alone, since a MIDI keyboard's keys play notes already.

## Keys as they ship

Under the pointer, each key on a row shows an **x** that removes it. A row's right-click menu has the rest: **Listen**, the keys it ships with back, **Forget its keys**, and its MIDI as the control's own right-click menu has it - **Learn MIDI**, and **Forget MIDI** for each binding. **Restore default keys**, at the top, puts every action's shipped keys back and switches every section of note keys on, leaving the MIDI.

Only the keys you change are kept, so a key SIDbase moves in a later version reaches every action you have left alone. The keys as they ship are on the [Keyboard](keyboard.md) page.

## Keys files

**Save keys...**, at the top, writes your keys to a `.sidkeys` file: what you changed, with the note key sections you switched off and the [Mouse](input.md#mouse) section's keys. **Load keys...** puts a file's keys in place of yours, as one undo step, and so does a `.sidkeys` file dropped on the window. Use them to move your keys to another computer, or to keep a set laid out as another tracker or DAW lays its keys out. Your MIDI stays as it is.

## Undo

Every change to the keys - a key listened onto a row, an **x**, a row's keys put back or forgotten, a section of note keys switched on or off, **Restore default keys**, **Load keys...** - is a step in the history: **Undo** takes it back, a key moved off another action going back there too, and the **History** window lists it. A song saved before the step still counts as saved. A MIDI binding is not a step.

## What does not move

- `Ctrl` + `C`, `Ctrl` + `X` and `Ctrl` + `V` - copy, cut and paste - are the system's own keys, which every text field uses too. Their rows still take MIDI.
- `Esc` backs out of whatever is open - a menu, a drag, a text field, a Listen - whatever else it is bound to. **Close the tab** keeps it too, since a Listen stops on `Esc`. That row still takes MIDI.
- Tracker's hex digits, `0` to `9` and `A` to `F` in the instrument and command columns, are typing.
- The wheel's keys - `Ctrl` zooms, `Shift` scrolls sideways, `Ctrl` + `Shift` changes the rows' height - and `Shift` held for finer steps while a value is dragged. The mouse's other keys are the [Mouse](input.md#mouse) section's, below.

## Mouse

At the foot of Keys, the gestures a held key makes something else of: in the clip editor, copying what you drag, a gate off, a gate on, adding to the selection, a note on every step a double-click drags over, and a bend point between semitones; on the timeline, a linked copy and a copy of the clips you drag, a split, adding to the selection, zooming on the ruler, the record range, and arming a voice from its header. Each row ends in a list of its keys - `Ctrl`, `Alt`, `Shift` or two of them, the ones SIDbase ships marked - so a copy on `Ctrl` + drag, as in Reason, is one pick away. `Ctrl` is `Cmd` on a Mac.

Two gestures of one view on the same keys where both are decided - a press and a drag on a clip, say, or two drags of a note - both are red: one of the two could never happen. A click and a drag on the same thing can share keys, as the clip editor's copy on `Ctrl` + drag and gate off on `Ctrl` + click do. A change is a step in the history, as a key's is, and the menus and hints show the new keys.

## The note keys

The three **Note keys** sections are the computer keyboard's piano, on two rows of keys as they ship: one octave under **Oct**, the octave **Oct** shows, and the start of the one above. They play along in the DAW view and enter notes in Tracker's note column. Their signs - `,` `.` `;` `/` - are the keys in those places on a US keyboard, so the piano keeps its shape on any keyboard, and Keys shows each as your keyboard prints it: on a Swedish one the top E's is `-`. Every other key is the one that types it, wherever your keyboard has it: Tracker's gate off is the key that prints `-`, so on a Swedish keyboard the top E's key puts a gate off in Tracker. On a keyboard laid out otherwise - AZERTY, QWERTZ - listen the keys in those places onto the notes, one note at a time. The letters on the piano along the instrument editor follow them.

Each of the three has a switch on its heading. On, its keys play their notes, and any other action given one of them does nothing: the key is dimmed on that action's row, and its hover says which note has it. Off, the section's rows are dimmed and do not listen, and those other actions have the keys - with a MIDI keyboard to play on, switching off the octaves either side of **Oct** frees 17 keys. A section keeps its keys while it is off.

Four actions ship on note keys for that: under **Play-along**, `L`, `R`, `M` and `S` switch [legato, record-arm, mute and solo](daw.md#the-three-voice-tracks) for every voice your keys play on - `M` and `S` once **Note keys, Oct - 1** is off, `L` and `R` once **Note keys, Oct** is.

## MIDI

The MIDI column shows a row's binding, short: the controller's CC number, or the MIDI key's number. Hover it for the controller and channel, and any other bindings. Every action can take a MIDI binding, copy, cut and paste among them, and a binding acts where the row's keys would: a button bound to **Delete what is selected** deletes what `Delete` would, where the keys are. The transport's buttons are the exception, as on the toolbar: a MIDI button plays, stops or jumps whatever has the keys. **Preferences > MIDI** has the controllers themselves - which ones the editor listens to, whether their keys play notes - and each one's bindings.
