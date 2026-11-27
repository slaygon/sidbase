# egui-winit 0.37.0, vendored

egui-winit as published on crates.io: version 0.37.0, upstream emilk/egui at 7c0b404
(`crates/egui-winit`), licensed MIT OR Apache-2.0. `editor/egui/Cargo.toml` puts it in place of the
registry's copy with `[patch.crates-io]`.

Every change made here is marked `SIDBASE LOCAL DIVERGENCE` in place, and `docs/DECISIONS.md` says
why. On an egui upgrade, vendor the new version as published, re-apply the marked changes, and run
the gates: cargo only warns "patch ... was not used" when the versions part, and then builds against
the upstream crate without them.

The changes:

- In `State::on_keyboard_input` numpad digit n is reported as F25 + n whatever NumLock says, key and
  physical key alike, where upstream reports the top-row digit -- one key to egui, which keeps a down
  state per key -- so the editor gives the numpad's digits to its page keys (2026-10-13).
  `tools/gates/numpaddrive.py`, which `ui_gate.sh` runs, presses the keypad's own keys in the real
  editor and fails without it.
- A `CursorLeft` arriving while a mouse button is held is held back (`buttons_held`,
  `left_while_held`): the pointer stays where it was last seen, and egui gets its `PointerGone` once the
  last button comes up, or the window loses the focus, and only if the pointer then stands outside the
  window (`pointer_inside`). Upstream passes it on at once, and egui gives that frame and the next no
  pointer movement while egui-winit stops setting the cursor, so a drag out of the window lost its
  movement at the edge (2026-10-19).
- A press ends its frame's pointer input (`push_pointer_event`, `pressed_in_frame`, `after_press`): the
  pointer events that come after a press in the input being gathered -- moves, raw motion, buttons, the
  pointer gone -- go into the next frame, behind the first press among them in their turn, and that
  window's next frame is asked for; a middle press's paste of the PRIMARY selection goes with its
  press. egui hit-tests a frame once, where its last pointer event left the pointer, so a
  press sharing its frame with the moves after it was tested where they ended: one tester's Mac handed
  each press over with some 80 ms of the moves after it while a song played, and every press on the
  output wave's 6 px handle missed it (2026-10-19, docs/BUGS-editor.md u23). The touch simulation is
  left as upstream has it.
