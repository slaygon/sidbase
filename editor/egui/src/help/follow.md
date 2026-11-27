# Follow modes

The three SID voices don't stay in step: patterns differ in length, and a voice can loop early. So "follow the playhead" has four answers here, tracking different things.

| Mode | Where | Tracks |
|---|---|---|
| [Tracker follow](follow.md#tracker-follow) | Tracker view, always on | Each voice column rides its *own* voice; the order list the lead voice. |
| [Follow playback](follow.md#follow-playback) | DAW view, toggle | The *lead* voice - the one furthest through the song - kept in view on the timeline. |
| [Follow playback in the clip editor](follow.md#follow-playback-in-the-clip-editor) | Clip editor, toggle | The open clip's *own* voice, opening each clip it plays through. |
| [Live clips](follow.md#live-clips) | Live clips tab | All three voices at once, each in its own row centred on its own cursor. |

## Tracker follow

No toggle: in a tracker the cursor row *is* the playhead. One focus row stays about 40% down the view and the music scrolls past it.

Unlike the DAW's, **each voice column scrolls independently, to its own voice's tick**, so the columns can show different step numbers - which is what the chip is doing.

The order list is centred on the **lead** voice, with a marker per voice on that voice's current block. A voice that loops early moves its marker back up the list while the others go on, so a desynchronised arrangement reads at a glance.

## Follow playback

The crosshair beside **Snap to grid** on the toolbar.

The timeline has one scroll for all three tracks, so it follows the **lead voice** - the furthest through the song - and nothing playing is ever off-screen to the right: the view jumps a bar before the playhead reaches its edge, leaving a bar behind it. Each track still draws **its own playhead line** at its own voice's position.

**Follow off is the editing mode:**

Every view falls back to the shared manual playhead - the one the DAW ruler scrubs and the Tracker arrow keys move - one value across both views. Turn follow off to work on a passage while the song plays on around it.

## Follow playback in the clip editor

The crosshair in the clip editor's own toolbar, independent of the main toolbar's. While the song plays it keeps the playhead of the open clip's voice in view, jumping along as the timeline does - 4 steps before the edge, leaving 4 steps behind it - and when that voice plays on into another clip, it opens that clip, the view held still as a click on a shadow note holds it. In a gap between clips the clip stays open, and nothing moves while a mouse button is down, so a drag is never pulled from under the pointer. The editor remembers it.

## Live clips

A tab under the timeline; `Esc`, or a click on its tab, closes it. It answers not "where are we in the song" but **"what is each voice playing right now, in detail"**.

One row per voice, each **centred on that voice's own cursor**: a fixed playhead line down the middle, the music sliding under it. All three voices are followed at once and independently, which the single-scroll timeline can't do.

Each row shows:

- the voice number and the **name of the clip it is currently in**, or `gap` between clips;

- its current **tick**;

- the playing clip's notes, full strength;

- its **neighbours dimmed** - the clip that just ended and the one coming next.

The zoom comes from the song: twice the longest clip fits across, a whole clip with context either side, so the scale never shifts under playback.

**When to reach for which:**

**Follow playback** for arranging: the song's shape and where you are in it. **Live clips** for listening closely to how the voices interact: all three on comparable axes, with their notes rather than a thumbnail. **Tracker follow** for reading the data as it plays.
