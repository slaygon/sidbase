/*
 * This file is part of libsidplayfp, a SID player engine.
 *
 * Copyright 2011-2024 Leandro Nini <drfiemost@users.sourceforge.net>
 * Copyright 2007-2010 Antti Lankila
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program; if not, write to the Free Software
 * Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
 */

#ifndef RESAMPLER_H
#define RESAMPLER_H

#include <cstdint>

namespace reSIDfp
{

// SIDbase divergence from libresidfp: the resamplers' rate. Upstream holds each resampler's phase,
// and its cycles per output sample, in 1/1024 of an input sample and truncates the ratio into it,
// so the output rate is off by up to one part in 2*1024 per resampler. TwoPassSincResampler chains
// two: at PAL and 48 kHz they truncate 8334.855 to 8334 and 2582.297 to 2582, and the samples come
// out 217.6 ppm too many, 13 ms a minute behind a C64. Here the phase is held in 1/2^20, the ratio
// floored into that, and what the floor drops is carried from one output sample to the next, so
// the long-run rate is the one asked for, exactly. The phase handed to the FIR tables and to the
// interpolator stays 1/1024: that is the filter's resolution, not the rate, and changing it would
// change the sound rather than the tempo.
constexpr int OFFSET_BITS = 20;
constexpr int OFFSET_SCALE = 1 << OFFSET_BITS;
/// What fir() and the interpolator take, in bits of an input sample.
constexpr int PHASE_BITS = 10;

/**
 * Abstraction of a resampling process. Given enough input, produces output.
 * Constructors take additional arguments that configure these objects.
 */
class Resampler
{
protected:
    Resampler() = default;

public:
    virtual ~Resampler() = default;

    /**
     * Input a sample into resampler. Output "true" when resampler is ready with new sample.
     *
     * @param sample input sample
     * @return true when a sample is ready
     */
    virtual bool input(int32_t sample) = 0;

    /**
     * Output a sample from resampler.
     *
     * @return resampled sample
     */
    virtual int32_t output() const = 0;

    virtual void reset() = 0;
};

} // namespace reSIDfp

#endif
