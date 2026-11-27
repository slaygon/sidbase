# 8-bit basics

The C64 and the SID's registers work in bytes. These are the number rules the rest of the help takes for granted.

## Hex

Values are written in hexadecimal, marked with a `$`: a digit runs from `0` to `9` and on through `A` to `F`, 0 to 15, so `$10` is 16 and `$ff` is 255. A byte is two digits, `$00` to `$ff`.

Each digit is four bits, a **nibble**, so a byte holding two small values gives each a digit: an envelope's `$09` is attack 0 and decay 9, and a filter's resonance and routing share a byte the same way.

## Bits as switches

Some bytes are eight on/off switches rather than a number. The commonest is the SID's control byte, a **Waveform** step's value: its first digit picks the waveform - `$10` triangle, `$20` sawtooth, `$40` pulse, `$80` noise - and its second holds `$01` gate, `$02` sync, `$04` ring modulation and `$08` test. The switches add up: `$41` is pulse with the gate on, `$11` the same for triangle, and `$51` pulse and triangle together.

## Wrapping round

A byte has nothing past `$ff`: one more is `$00`, and one less than `$00` is `$ff`. Anything that keeps adding - a slide, a curve that climbs every lap, an offset - runs off one end of the range and comes back in at the other; the wider values below wrap at their own top, a pulse width from `$fff` to `$000`. On a pulse width it's heard as a click, on a cutoff as the filter jumping from shut to wide open, or back.

## Negative numbers and fractions

Where a byte is a step up or down - a bend's semitones, say - its top half counts down: `$ff` is -1, `$fe` -2, and so on to `$80`, -128, while `$00` to `$7f` are 0 to 127. Adding `$ff` and wrapping round is the same as taking 1 away. The editor shows such steps signed, `+3` or `-12`, except where you type the byte itself, as in Tracker's command columns.

A byte can be a fraction too, in 256ths: a bend's fine part of `$80` is half a semitone.

## Wider values

The SID takes three values in more than eight bits, split over two registers:

| Value | Bits | Range |
|---|---|---|
| Frequency | 16 | `$0000` - `$ffff` |
| Pulse width | 12 | `$000` - `$fff` |
| Filter cutoff | 11 | `$000` - `$7ff` |

More bits make finer steps. An 8-bit cutoff - the filter's **Start** knob, a filter table, the **CTO** command - is the top eight of the eleven bits: its `$10` is a curve's `$080`, and the seven values between two of its steps are out of its reach.
