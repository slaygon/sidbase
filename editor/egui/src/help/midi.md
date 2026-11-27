# MIDI

**Preferences > MIDI** holds the editor's MIDI settings, kept between runs in `sidbase/midi.txt` in your config folder; none of it reaches the song or an exported `.sid`.

**Help** in the window's header takes this help away, and the Song settings and Export pages' with it. Where the window is too narrow for this help beside the settings, it's in the help window (`F12`). Playing, learning and recording with a controller are under [MIDI](keyboard.md#midi) on the Keyboard page.

## MIDI

### Pitch bend range

How far the pitch wheel bends the notes your MIDI keys play, either way: 1 to 24 semitones. One range serves every controller.

The **bend** strip beside the piano keys, at the foot of the window while the instrument editor is open, bends by the same range: a MIDI pitch wheel moves it, and dragging it bends the notes you are playing. A take records the wheel's bends as bend dots on its notes ([Pitch bends](clips.md#pitch-bends)), and with **Take logs** on, its log keeps every move of the wheel too. The strip's drags are not recorded.

### Take logs

Each take writes a log of how it was played: every key, pitch wheel and knob move from your controllers, each with the moment it came and the step and frame you were hearing then, and the clips the take made. A log is a file for studying a take - how far and how fast a bend goes, say - never part of the song or its undo history.

A log is named `take-` and the date and time its take began, in the **takes** folder beside this page's settings: `%APPDATA%\sidbase\takes` on Windows, `~/.config/sidbase/takes` on a Mac and on Linux. Both are hidden, so **Show take logs** opens it in Explorer, the Finder or your file manager. After each take the status bar gives the log's file name.

### Controller

The controller the rows below are about. Every MIDI input the editor finds is a controller here, with settings and bindings of its own: a knob learned on one controller turns its control from that one only, so one controller's knob can turn **Oct** while another's keys play.

The number in a box beside each is its place in this list. A control's right-click menu and **Preferences > Keys** show that number, not the name, for the controller a binding belongs to; hover it there for the name.

A controller plugged in is found within a second or so, and the rows turn to it - unless another, plugged in and listened to, has been played since it came online. A port that is only there, such as a network MIDI service's, never holds the rows. One unplugged stays in the list, marked *not plugged in*, with its settings and bindings, and finds them again plugged back in, even at another address. One not listened to is marked *off*.

With no MIDI input at all, **Look again** looks for one plugged in since.

### Listen

Whether the editor opens this controller, as it does each one the first time it meets it. *Off*, the editor closes the input: nothing on it does anything here, its bindings rest, and another program can open it.

### Keys play notes

Switching it off lets go of a key held. *Off*, a key or button bound to a control with **Learn MIDI** still turns that control, and the knobs and wheels still work: for a pad controller, or a knob box whose buttons send notes.

### Bindings

Each control learned on this controller: the key, knob or wheel, and the control it turns. After them, marked *any controller*, come the bindings every controller turns, made before controllers had bindings of their own. A control's right-click menu can forget them too, with a **Forget MIDI** for each binding.

To add one, right-click a control that takes one - the Envelope and Vibrato knobs, **Oct**, **Instr**, a voice's **A**, **L** and **R** and an Arp voice's speed, the transport's buttons, **Loop** among them, and the DAW view's ruler, for the record range's start and end - pick **Learn MIDI**, then move a knob or press a key on this controller.
