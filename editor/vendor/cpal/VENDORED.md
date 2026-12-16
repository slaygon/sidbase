# cpal 0.18.2, vendored

cpal as published on crates.io: version 0.18.2, upstream RustAudio/cpal at e1612d5d, licensed
Apache-2.0. `editor/egui/Cargo.toml` puts it in place of the registry's copy with `[patch.crates-io]`.
The package's source, examples, build script, manifest, LICENSE and README are as published.

Every change made here is marked `SIDBASE LOCAL DIVERGENCE` in place, and `docs/DECISIONS.md` says
why. This copy is meant to go: once a cpal release has all three, take that release from the registry,
drop the `[patch.crates-io]` line and this directory, and drop cpal from the vendored crates
`tools/public/licenses/gen.py` reads from a path.
Until then, on a cpal upgrade, vendor the new version as published and re-apply the marked changes:
cargo only warns "patch ... was not used" when the versions part, and then builds against the
upstream crate without them.

The changes:

- `TimeBase::to_stream_instant` in `src/host/asio/stream.rs` is RustAudio/cpal#1396 as proposed,
  over master's wrapping adds, with the pull request's three tests (2026-11-18). 0.18.2 took every
  step back in a driver's `systemTime` for the 49.7-day wrap of `timeGetTime()`, and Focusrite USB
  ASIO steps back several times a second, so `epoch + ns` passed u64 within about ten minutes of the
  stream starting: in a release build every `playback` then stood centuries after its `callback`
  until the stream was opened again, and a debug build panicked in the driver's callback, which ends
  the process. Now only a step back of more than half the period is a wrap, and an instant never runs
  back: a smaller step repeats the latest one. Only an ASIO build compiles the file, so its tests run
  only on Windows, with cpal's `asio` feature.
- A driver asking for another buffer size (`kAsioBufferSizeChange`) is refused and the stream
  reported invalid, as for a reset, so the application opens it again: `add_event_callback` in the
  same file, as RustAudio/cpal#1432 suggests (2026-12-15). 0.18.2 took the new size for the stream's
  while the driver's buffers stayed as they were made, and wrote past the end of every one that had
  grown.
- An ASIO device asked for by its id loads that driver alone (`Host::device_by_id`, and `Device::of`
  out of `Devices::next`, 2026-12-15). The trait's own looks through `devices`, which loads every
  driver before it, and a driver that crashes takes the process with it.
