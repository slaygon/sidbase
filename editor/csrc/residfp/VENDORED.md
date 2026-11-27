# libresidfp, vendored

Upstream: https://github.com/libsidplayfp/libresidfp
Version: 1.3.0 (tag `v1.3.0`, commit 5393471)

## What was taken

The files of upstream's `src/` that the build compiles or includes, plus `AUTHORS`, `COPYING` and
`README.md` from its top level. Left out: `State.cpp` (saving and restoring a chip's state, which
nothing here calls), `resample/test.cpp` (upstream's unit tests), the `residfp/` public interface
but for `residfp_defs.h`, and the configure template `siddefs-fp.h.in`.

## Where it differs from upstream

Each change is marked `SIDbase` where it is made. `diff -r <libresidfp>/src editor/csrc/residfp`
shows these and the files named above, nothing else.

- `siddefs-fp.h` is written by hand in place of the header configure makes, with upstream's
  defaults. The build passes MSVC `/Zc:__cplusplus`, which the header's language checks need.
- The output rate: `resample/Resampler.h`, `SincResampler.h`, `SincResampler.cpp` and
  `ZeroOrderResampler.h`. Upstream truncates each resampler's ratio to 1/1024 of an input sample,
  and at PAL and 48 kHz the two passes of the sinc resampler then put out 217.6 ppm too many
  samples. Here the ratio is held in 1/2^20 and the remainder carried, so the rate is exact.
- The filter models are never deleted: `FilterModelConfig6581` and `FilterModelConfig8580`,
  header and source. `exit()` runs static destructors while other threads may still be clocking
  chips, and a model destroyed under `Filter::clock` aborts the process.
- Additions for the editor's views, none of which changes what a chip plays: in `SID.h` the
  accessors `envLevel`, `envState`, `envSustain`, `oscPhase`, `waveOut`, `noiseSR` and `voiceOut`,
  `clockScope` (the per-voice scope's tap) and `filterProbe` (the filter alone, through EXT IN);
  their readers in `Voice.h` (`probeOutput`), `WaveformGenerator.h` (`readWaveformOutput`,
  `readShiftRegister`, `hasWaveform`) and `EnvelopeGenerator.h` (`readState`, `readSustain`).
- `EnvelopeGenerator::resyncRate` and `SID::envResync`: put a voice's envelope rate counter back
  to its reset value, which no register write can do. The editor's live notes use it to attack at
  once.
