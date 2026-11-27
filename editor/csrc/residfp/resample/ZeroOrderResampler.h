/*
 * This file is part of libsidplayfp, a SID player engine.
 *
 * Copyright 2011-2013 Leandro Nini <drfiemost@users.sourceforge.net>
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

#ifndef ZEROORDER_RESAMPLER_H
#define ZEROORDER_RESAMPLER_H

#include "Resampler.h"

#include "siddefs-fp.h"

namespace reSIDfp
{

/**
 * Return sample with linear interpolation.
 *
 * @author Antti Lankila
 */
class ZeroOrderResampler final : public Resampler
{
    friend class State;

private:
    /// Last sample
    int32_t cachedSample = 0;

    /// Number of cycles per sample
    const int cyclesPerSample;

    // SIDbase divergence (see Resampler.h): what flooring the ratio into cyclesPerSample drops,
    // carried into sampleOffset.
    const double cyclesPerSampleRest;
    double rest = 0.;

    int sampleOffset = 0;

    /// Calculated sample
    int32_t outputValue = 0;

public:
    // SIDbase divergence (see Resampler.h): OFFSET_SCALE and a carried remainder in place of 1024
    // and truncation.
    ZeroOrderResampler(double clockFrequency, double samplingFrequency) :
        cyclesPerSample(static_cast<int>(clockFrequency / samplingFrequency * OFFSET_SCALE)),
        cyclesPerSampleRest(clockFrequency / samplingFrequency * OFFSET_SCALE - cyclesPerSample)
    {}

    bool input(int sample) override
    {
        bool ready = false;

        // The interpolation weight is taken down to 1/1024 before it is multiplied: at
        // OFFSET_SCALE the product would overflow an int.
        if (unlikely(sampleOffset < OFFSET_SCALE))
        {
            const int phase = sampleOffset >> (OFFSET_BITS - PHASE_BITS);
            outputValue = cachedSample + (phase * (sample - cachedSample) >> PHASE_BITS);
            ready = true;
            sampleOffset += cyclesPerSample;
            rest += cyclesPerSampleRest;
            if (rest >= 1.)
            {
                rest -= 1.;
                sampleOffset++;
            }
        }

        sampleOffset -= OFFSET_SCALE;

        cachedSample = sample;

        return ready;
    }

    int32_t output() const override { return outputValue; }

    void reset() override
    {
        sampleOffset = 0;
        rest = 0.;
        cachedSample = 0;
        outputValue = 0;
    }
};

} // namespace reSIDfp

#endif
