// C ABI over one reSIDfp::SID instance, so the Rust preview backend can drive
// the hardware-accurate reSIDfp engine (vendored under csrc/residfp/) in place
// of the older resid-rs (reSID) crate. Mirrors exactly the calls lib.rs made
// against resid-rs: new / set-sampling / reset / write / clock.
//
// Instance-based (opaque handle) on purpose: per-voice waveform extraction can
// later be done with zero engine changes by running three more SIDs, each fed a
// single voice's registers. The pre-filter per-voice signal already exists as
// reSIDfp::Voice::output() (see SID::clock() in residfp/SID.h, the
// filter->clock(voice[0],voice[1],voice[2]) mix point).
#include "residfp/SID.h"
#include "residfp/Dac.h"
#include "residfp/WaveformCalculator.h"
#include "residfp/FilterModelConfig6581.h"
#include "residfp/array.h"  // matrix_t is at global scope, not in reSIDfp

using reSIDfp::SID;

static inline SID* self(void* h) { return static_cast<SID*>(h); }

extern "C" {

// Constructor defaults to MOS8580 and calls reset(); the caller must still set
// sampling parameters before clock() (the resampler is null until then).
void* sidfp_new(void) { return new SID(); }

void sidfp_free(void* h) { delete self(h); }

// method: 0 = DECIMATE (fast), 1 = RESAMPLE (accurate, what the preview uses).
// Returns 0 on success, 1 if reSIDfp rejects the clock/sample-rate ratio.
int sidfp_set_sampling(void* h, double clock_hz, double sample_hz, int method) {
    try {
        self(h)->setSamplingParameters(
            clock_hz,
            method ? reSIDfp::RESAMPLE : reSIDfp::DECIMATE,
            sample_hz);
    } catch (const reSIDfp::SIDError&) {
        return 1;
    }
    return 0;
}

void sidfp_reset(void* h) { self(h)->reset(); }

// Chip model: 1 = MOS6581, 2 = MOS8580 (the PSID header's own encoding, which is what the song
// stores). Rebuilds the DAC and filter tables, so it is a setup call.
void sidfp_set_model(void* h, int model) {
    self(h)->setChipModel(model == 1 ? reSIDfp::MOS6581 : reSIDfp::CSG8580);
}

// Envelope/waveform DAC subthreshold leakage, on (reSIDfp's level for the model) or off. With it
// on, a voice whose envelope reads 0 still passes its waveform at ~-43 dB (6581), which is audible
// when that voice's oscillator is synced to something musical. This chip's own setting; it
// rebuilds the DAC tables, so it is a setup call.
void sidfp_set_dac_leakage(void* h, int enable) {
    self(h)->setDacLeakage(enable != 0 ? 1.0 : 0.0);
}

// libresidfp's background noise, added after the output stage, at `level` 1-8 (each step 6 dB).
// Level 0 is not offered: upstream's Noise::setLevel computes 1 << -1 there.
void sidfp_set_noise_level(void* h, int level) {
    if (level >= 1 && level <= 8) self(h)->setNoiseLevel(level);
}

// Toggle the resonant filter emulation. Used by the per-voice scope: filter on =
// post-filter "waveform" view, filter off = raw "oscillator" view. The external
// C64 RC filter still applies either way (negligible at audio frequencies).
void sidfp_enable_filter(void* h, int enable) { self(h)->enableFilter(enable != 0); }

// reSIDfp's filter knobs, 0.5 their default. The curve, of whichever model the chip is: a 6581's
// cutoff DAC zero, 6.15 .. 8.15 V from 0 to 1, dark to bright; an 8580's integrator control
// voltage, 1.8 .. 1.2 V, bright to dark -- what VICE's reSID calls the filter bias. And the 6581's
// range, 0 dark .. 1 bright: its transistors' uCox, 1 .. 40 uA/V^2, which moves the whole span.
// The range lives in reSIDfp's one 6581 model config, so it reaches every 6581 chip in the
// process. The real chips' filters are measured against these (tools/studies/c64rig).
void sidfp_set_filter_curve(void* h, double curve) {
    if (self(h)->getChipModel() == reSIDfp::MOS6581)
        self(h)->setFilter6581Curve(curve);
    else
        self(h)->setFilter8580Curve(curve);
}

void sidfp_set_filter_6581_range(void* h, double adjustment) { self(h)->setFilter6581Range(adjustment); }

void sidfp_write(void* h, int reg, unsigned char val) { self(h)->write(reg, val); }

// A register read as the 6510 makes one: OSC3 ($1b) and ENV3 ($1c) off voice 3, the bus value the
// last access left elsewhere. Only a measurement reads the chip; the player never does.
unsigned char sidfp_read(void* h, int reg) { return self(h)->read(reg); }

// reSIDfp's combined-waveform strength: 1 average (its default), 2 weak, 3 strong -- named, as the
// enum's own values start at 0. Anything else is ignored. Rebuilds the pulldown tables, so a setup
// call.
void sidfp_set_combined_waveforms(void* h, int cws) {
    switch (cws) {
        case 1: self(h)->setCombinedWaveforms(reSIDfp::AVERAGE); break;
        case 2: self(h)->setCombinedWaveforms(reSIDfp::WEAK); break;
        case 3: self(h)->setCombinedWaveforms(reSIDfp::STRONG); break;
        default: break;
    }
}

// Clocks exactly `cycles` c64 cycles and writes the produced samples into buf,
// returning the count. reSIDfp emits ~cycles*sample_hz/clock_hz samples in one
// call and does NOT bound to buf_len, so the caller sizes buf for `cycles`
// (lib.rs caps the chunk it passes). buf_len is accepted for future bounding.
int sidfp_clock(void* h, unsigned int cycles, short* buf, int buf_len) {
    (void)buf_len;
    return self(h)->clock(cycles, buf);
}

// Like sidfp_clock, but also fills wavtap with voice `tap`'s raw oscillator
// (pre-envelope, pre-filter) at each sample -- the scope's "oscillator" view.
// buf carries the mixed post-filter output (the "waveform" view). Same sizing
// rule as sidfp_clock; both buf and wavtap must hold the produced sample count.
int sidfp_clock_scope(void* h, unsigned int cycles, short* buf, short* wavtap, int tap) {
    return self(h)->clockScope(cycles, buf, wavtap, tap);
}

// The filter stage alone, `cycles` times, EXT IN taking in[i] on cycle i (SID::filterProbe): the
// editor's filter response measures the chip's own filter with it. out must hold `cycles` values.
void sidfp_filter_probe(void* h, const short* in, unsigned short* out, unsigned int cycles) {
    self(h)->filterProbe(in, out, cycles);
}

// The 6581's cutoff DAC, the voltage each of the 2048 cutoff values puts on its integrators (what
// Filter6581 builds at its default curve position): the 6581's cutoff moves with the register only
// through it, unevenly, so the editor's filter response reads every cutoff value's place off it.
void sidfp_filter_dac_6581(unsigned short* out) {
    const unsigned short* dac = reSIDfp::FilterModelConfig6581::getInstance()->getDAC(0.5);
    for (int i = 0; i < 2048; i++)
        out[i] = dac[i];
    delete [] dac;
}

// Current envelope level (0-255) of voice `v` (0-2). Real hardware only exposes voice 3's
// envelope, via ENV3 ($d41c); reading all three is a preview-only capability, so this is a
// debug/scope view, not something a C64 routine could do.
unsigned char sidfp_env(void* h, int v) {
    if (v < 0 || v > 2) return 0;
    return self(h)->envLevel(v);
}

// The ADSR state machine's state (0 attack, 1 decay-sustain, 2 release) and its sustain level.
// The state is the chip's own, not inferred from the counter: decay and sustain are ONE state
// and the counter steps down with flat gaps, so a slope-derived stage alternates between them.
unsigned char sidfp_env_state(void* h, int v) {
    if (v < 0 || v > 2) return 0;
    return self(h)->envState(v);
}

unsigned char sidfp_env_sustain(void* h, int v) {
    if (v < 0 || v > 2) return 0;
    return self(h)->envSustain(v);
}

// The voices alone, `cycles` times (SID::clockDigital): their readbacks as clock() leaves them, no
// output made. A measurement's chip, never one that is heard.
void sidfp_clock_voices(void* h, unsigned int cycles) { self(h)->clockDigital(cycles); }

// Reset voice `v`'s envelope rate counter (SIDBASE LOCAL DIVERGENCE, EnvelopeGenerator.h
// resyncRate): the live note's way past the ADSR delay bug. No C64 routine can do this.
void sidfp_env_resync(void* h, int v) {
    if (v < 0 || v > 2) return;
    self(h)->envResync(v);
}

// The rest of voice `v`'s signal path, for the signal-path view: the 24-bit oscillator
// accumulator (phase), the 12-bit digital waveform output, and the amplitude modulator's
// analog result (waveform DAC x envelope DAC). Like sidfp_env these read state the last
// clock stored -- they do not clock the chip and have no side effect, so a probe cannot
// perturb what is being probed. Preview-only; hardware exposes none of it.
unsigned int sidfp_osc_phase(void* h, int v) {
    if (v < 0 || v > 2) return 0;
    return self(h)->oscPhase(v);
}

unsigned int sidfp_wave_out(void* h, int v) {
    if (v < 0 || v > 2) return 0;
    return self(h)->waveOut(v);
}

// Voice v's 23-bit noise shift register. 0 means its noise is LOCKED: it stays at 0 until the
// chip is reset or the voice's TEST bit is set and cleared again (see
// WaveformGenerator::readShiftRegister). Returns ~0 for a bad voice
// index so a caller's "is it zero" test cannot read an out-of-range voice as locked.
unsigned int sidfp_noise_sr(void* h, int v) {
    if (v < 0 || v > 2) return 0x7fffffu;
    return self(h)->noiseSR(v);
}

float sidfp_voice_out(void* h, int v) {
    if (v < 0 || v > 2) return 0.0f;
    return self(h)->voiceOut(v);
}

// THE 12-BIT DIGITAL OUTPUT THE WAVEFORM GENERATOR MAKES at a given accumulator, as a PURE
// function of (model, waveform bits, accumulator, pulse width) -- reSIDfp's own measured tables,
// no chip instance and no clocking.
//
// It exists for the signal-path view, which draws a waveform at PIXEL resolution by
// interpolating the accumulator between its trace samples: sampling a running chip 128 times a
// frame is nothing like dense enough to draw a waveform, but the accumulator advances linearly
// between register writes, so the shape can be reconstructed exactly IF the output is a function
// of it. For a single waveform it is; for a COMBINED one it is a table, which is why the view
// drew an idealisation and could not show a combination changing at all.
//
// The arithmetic is `WaveformGenerator::output()`'s, reproduced in the order that function uses
// it (`writeCONTROL_REG` picks the rows):
//
//   wave = model_wave[waveform & 3]          pulldown per (waveform & 7), 3->0 5->1 6->2 7->3
//   out  = wave[acc >> 12] & (no_pulse | pulse_output)        then the pulldown, where there is one
//
// NOISE IS NOT A FUNCTION OF THE ACCUMULATOR -- it is the LFSR's, and a combination including it
// also clobbers that register -- so waveform 8..15 is refused here and the caller keeps drawing
// what it drew before. RING MODULATION is likewise left out: it XORs in the PREVIOUS voice's
// accumulator, which this signature does not carry.
//
// The tables are the singleton's and the pulldown is held per model: `buildPulldownTable` takes a
// lock and searches its cache, and this is called once per drawn sample.
unsigned int sidfp_wave_table(int model, int waveform, unsigned int accumulator, unsigned int pw) {
    if (waveform < 1 || waveform > 7) return 0;
    const bool is8580 = model != 1; // the shim's own encoding: 1 = MOS6581, else MOS8580
    static rc_matrix_t pd[2];
    reSIDfp::WaveformCalculator* wc = reSIDfp::WaveformCalculator::getInstance();
    if (!pd[is8580]) {
        // AVERAGE is what `SID`'s constructor holds and nothing here changes it, so the strength
        // the audio chip bakes into its own tables is the strength this has to ask for.
        pd[is8580] = wc->buildPulldownTable(is8580 ? reSIDfp::CSG8580 : reSIDfp::MOS6581,
                                            reSIDfp::AVERAGE);
    }
    const rc_matrix_t wt = wc->getWaveTable();
    const unsigned int ix = (accumulator >> 12) & 0xfff;
    unsigned int out = static_cast<unsigned int>((*wt)[waveform & 0x3][ix]) & 0xfff;
    if (waveform & 0x4) {
        out &= ((accumulator >> 12) >= pw) ? 0xfff : 0x000;
    }
    int row = -1;
    switch (waveform & 0x7) {
        case 3: row = 0; break;
        case 5: row = 1; break;
        case 6: row = 2; break;
        case 7: row = 3; break;
        default: break; // a single waveform has no pulldown
    }
    if (row >= 0) {
        out = static_cast<unsigned int>((*pd[is8580])[row][out]) & 0xfff;
    }
    return out;
}

// The envelope DAC's output at each of the 256 levels, built as SID::setChipModel builds the
// chip's own envDAC (residfp/SID.cpp), with the leakage on or off as sidfp_set_dac_leakage sets a
// chip's. On the 6581 the ladder is unterminated and its 2R/R off, so the levels are neither
// evenly spaced nor monotonic.
void sidfp_env_dac(int model, int leak, float* out) {
    reSIDfp::Dac dac(8);
    dac.kinkedDac(model == 1 ? reSIDfp::MOS6581 : reSIDfp::CSG8580, leak != 0 ? 1.0 : 0.0);
    for (unsigned int i = 0; i < 256; i++) {
        out[i] = static_cast<float>(dac.getOutput(i));
    }
}

} // extern "C"
