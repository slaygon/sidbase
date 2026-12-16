# asio-sys 0.4.0, vendored

asio-sys as published on crates.io: version 0.4.0, upstream RustAudio/cpal at e1612d5d, its
`asio-sys` directory, licensed Apache-2.0. `editor/egui/Cargo.toml` puts it in place of the
registry's copy with `[patch.crates-io]`, under the cpal beside it. The package's source, examples,
build script, manifest and README are as published but for their line ends, LF here; LICENSE is the
repository's, as the package has none. Only a Windows build compiles it.

Every change made here is marked `SIDBASE LOCAL DIVERGENCE` in place, and `docs/DECISIONS.md` says
why. This copy is meant to go: once an asio-sys release has all five, take it from the registry,
drop its `[patch.crates-io]` line and this directory, and drop asio-sys from the vendored crates
`tools/public/licenses/gen.py` reads from a path (its license is still in `extra/` there). Until
then, on an upgrade, vendor the new version as published and re-apply what it lacks: cargo only
warns "patch ... was not used" when the versions part, and then builds against the upstream crate
without them.

The changes, none of them in upstream's master on 2026-12-15:

- Both calls of `ASIOInit` hand it an initialized `ASIODriverInfo` (`host_info`): host version 2 and
  the desktop's window, as PortAudio gives. 0.4.0 left it uninitialized, and the SDK passes the
  window on to the driver's `init`.
- `create_buffers` refuses a preferred buffer size of 0 or less. 0.4.0 panicked holding the driver
  state's lock, and dropping the driver panicked again on that lock, which ends the process.
- `stream_data_type` refuses a sample type ASIO has no name for, where 0.4.0 ended the process the
  same way. Listing the drivers asks each for its type, so one installed was enough.
- `build.rs` puts the SDK's own directory on both include paths, as RustAudio/cpal#1468 does: SDK
  2.3.5, Steinberg's download since December 2026, does not compile without it.
- `build.rs` takes the SDK cached in the temporary directory only while it still holds `asio.h`, and
  otherwise fetches it again. Windows' cleanup of that directory removes old files and leaves the
  directories, which 0.4.0 took for the SDK.
