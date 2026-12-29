// player3.s -- the SIDbase player, with GoatTracker 2's frame layout.
//
// Copyright (C) 2026 Kenneth Mutka.
//
// This file is part of SIDbase, which is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free Software Foundation,
// either version 2 of the License, or (at your option) any later version. It comes with ABSOLUTELY
// NO WARRANTY; see COPYING for the details.
//
// A .sid file exported from SIDbase contains a copy of this player in binary form. As a special
// exception, the copyright holder gives you permission to use, copy, change and distribute that copy
// without restriction and without giving credit, on its own or as part of any project, commercial or
// not. The exception does not cover this source code.
//
// The wave-table walk (in chan), the toneportamento (fx_3), the vibrato (fx_4) and a few shorter
// stretches are adapted from GoatTracker 2's playroutine, by Cadaver of Covert BitOps, which is not
// under the GPL: "Use it, or song binaries created from it freely for any purpose, commercial or
// noncommercial."
//
//   * The song is a byte region at BLOB_ADDR: from the first page boundary, the tables, with the
//     frequency table and the command arrays last. pack3 (editor/sidcore/src/pack3/) writes it as
//     text (song_data.inc, included below at BLOB_ADDR, so c2 assembles it into this image) and as
//     binary (blob.bin), the same bytes.
//   * The song's constants are immediates. HR_AD/SR, FIRSTNOHR, OWNER, the filter and volume
//     seeds, the swing seed, the per-voice gatetimer defaults and START_LEAD are values pack3 binds by name
//     (song_defs.inc for c2, symbol bindings for the flat form). Where nothing else writes the
//     operand it is assembled in place; where the song's own commands move it, init seeds it, so a
//     second init restarts the song. Every song assembles its own image.
//   * Every feature is a code path. The command handlers, the effects, the glide/tie/accent/
//     transpose/escape decoders, the swing reload, the filter walker, the hard-restart block and
//     its opt-out compare are each #ifdef'd on an axis pack3 binds from the song. A path left out
//     is one no event of the song reaches, so the image with only the song's paths writes the same
//     registers as the image with every path in.
//   * fxtbl (the effect entry table) lives here, not in the blob: it is player data.
//
// Axes (pack3 binds them in song_defs.inc):
//   HR / NOHR      a hard-restarting / a no-HR instrument exists (both: the FIRSTNOHR compare)
//   LEGATO_INS     a legato instrument exists: no gate-off, no hard restart (the FIRSTLEGATO compare)
//   HR_PARK        PARK-style hard restart (0 = RUN)                      -- every CensorEd song
//   CMDS + CMD_*   any command row / the handler each row dispatches to
//   CMD2           a second command prefix on one event (v_newcmd2)
//   CMD_FILTER     c_filter and the sticky routing nibble flt_rout the SETF rows merge
//   GLIDE          a $b1/$b2 glide (fx 3, the chain); GLIDE_DEFAULT the $b1 form (ins_glide)
//   GLIDE_FUSED    a $b5 glide: the packer's fused curve; needs VIB_OFFSET + RT_SKIP 0
//   TIE ACCENT     a $9x tie / a $b3 sustain accent
//   TRANSPOSE      a $fe pair in an orderlist; INSTR_ESC a $b0 nn instrument escape; CMD_ESC a $bf nn
//                  command escape (rows 65-255 of a song over the stream byte's 64)
//   KEYON          $b4 on a hold: the gate rises on the fetch frame (GT2's KEYON)
//   GATE_TICK      (SidFactory2's rule) a $7f gate-off and a $b4 key-on land the frame after the tick, not
//                  on the fetch: SidFactory2 publishes its `---` / `+++` one frame after the row's tick
//                  (the note triggers set the grid); the hard restart alone is early. 21 c a frame
//   GATE_ON_TICK   (SID-Wizard's rule) the same two land on the tick's own frame, where SID-Wizard runs a row
//   NOTE_LATE      (SID-Wizard's rule) the tick of a note that ties or slides runs its commands and steps none
//                  of the voice's programs, and the new pitch -- or the slide's first step -- is the next
//                  frame's: SID-Wizard writes the waveform register there and nothing else
//   NDL            a $b7 nn on a note event: the whole note start -- its fetch, the hard restart in it, and its
//                  tick's event -- nn frames late. The late fetch is the voice's own fetch test, aimed at its
//                  frame; the late init runs as the voice's own tick frame
//                  (chan_late), its call in .plain re-pointed for that frame, and the count to it (v_ndl) runs
//                  from patched code -- so while no note is late a song pays only an event's test, a reload's
//                  dead load and a $bx prefix's compare
//   NST            the Note start command: $b8-$be on an event, what the voice's notes start again from that one on
//                  (v_nst). NST_P the pulse program runs on, NST_C the cutoff program does, NST_H no hard restart,
//                  NST_R no gate-off (Re-attack off): each the bit its switch sets there, bound where the song sets
//                  it. NST_TAB: a prefix is a row of two masks, so the switches its command leaves alone stay (else
//                  its own low bits are the state); NST_LONG: that row is the byte after a $be. NST_ON: a hard
//                  restart or a gate-off switched on as well, over the records' own (ins_cls, nst_cls)
//   START_ROWS     an export that begins at the loop's start: init runs the tempo, swing, volume and Sticky ARP
//                  rows in force there through apply_cmd, as the editor's seek replays them (start_rows: the
//                  voice's offset and the row each, $ff after the last); START_PHASE, a value, the swing's step
//                  there. Both bound by the export alone (`pack3::export::export_view`)
//   START_STATE START_PLAY START_CHIP   the same export: what else the song played to its start leaves, put in once
//                  the voices are seated -- how many bytes of the state region, of play's own operands and of
//                  the chip's registers, each a list of offsets and one of bytes (`pack3::export::start_state`)
//   START_HELD0 START_HELD1 START_HELD2   the same export, for a voice the start finds in the middle of a note: the
//                  song reads nothing for it on the frames ahead of the first tick, so init reads its first event
//   GOFF_LATE      (SID-Wizard's rule) an instrument's gatetimer is its own notes', by the one that is coming:
//                  every note is read two frames ahead, its voice's pulse program and effect stopped from there,
//                  and one with a gatetimer of 1 gets its gate-off and its hard restart the frame after (v_goff),
//                  by the voice's own fetch test aimed at that frame -- no other frame pays for it. The pulse stops
//                  where the window holds it, and nothing does ahead of a window that parks
//   LEGATO_STOP    (SID-Wizard's rule) a note with no gate-off ahead of it (LEGATO_INS, NST_R) stops its voice's
//                  programs at its fetch like one that has
//   HR_PULSE_HOLD  (the HR window setting's Pulse held) the pulse program stops for the hard-restart window (no
//                  TEST, the wave walks on): SidFactory2 and SID-Wizard hold their pulse walkers through their two
//                  window frames (RUN and PARK are not that)
//   NOHR_PULSE_HOLD the same hold for every note's window, a no-HR instrument's included: both players'
//                  window frames skip the pulse whatever the instrument's hard restart
//   ARP_WALK       (SidFactory2's rule) the exception: an outgoing record flagged INSTR_ARP_WALK
//                  (ins_gt bit 6, an SF2 T3 arpeggio) walks its pulse through the window, as driver 11 does on type 4
//   ARP_TAB        (SidFactory2's) a record carries an arp program -- a second pitch program on its
//                  own cursor and rate (atab, ins_arp/ins_arpspd), which driver 11 runs beside the wave
//                  table's note column and which cannot share slot 0 with it. Not ARP_WALK, which is the
//                  pulse rule for a record an SF2 T3 is running on
//   ARP_SF2        (SidFactory2's rule, the 1st Frame Arp setting) the arpeggio's first row lasts its speed in
//                  frames, one fewer than every other row: driver 11 seeds the counter from the speed ($11f2-$11f5),
//                  so at speed 0 its first row is not heard until the loop returns to it. Without it the first row
//                  is as long as the rest, as the lane shows it
//   ARP_STICKY     (the Sticky ARP setting) an ARP command selects its arpeggio for the voice's notes from there
//                  on (v_arpsel), which the note init takes before the record's own
//   CMD_ARP CMD_ARPM   the ARP command on a note's row / off one (c_arp / c_arpm); CMD_ARPCLR CMD_ARPCLRM its
//                  empty form under ARP_STICKY, each record's own arpeggio again
//   VIB_SF2        (SidFactory2's rule) driver 11's phase conventions for the one Vibrato: no phase reset on a
//                  frequency-setting wave row or a portamento row, the note init seeds the phase, and a commanded
//                  Vibrato restarts it (GT carries it)
//   VIB_CENTRE     (the per-song Vibrato centring setting) a Vibrato with an odd leg takes a half step
//                  first, so its wobble is centred on the note (SidFactory2's) rather than one step low (GoatTracker's)
//   CMD_VIBSET     c_vibset: the Vibrato's command -- p1 the rate (leg - 2) with bit 7 = the depth
//                  follows the note, p2 the depth -- GT's 4XY and SF2's T1, voice scope for the sounding note
//   PULSE_ON_FETCH (SidFactory2's rule) the fetching voice runs the pulse walker on the fetch frame
//                  (no effect): driver 11 steps its pulse program on every frame and reads rows at the tick, so a
//                  program that skips the fetch frame lands a frame late from there on (a ramp after a Set)
//   INS_ROUTE      the instrument routes the filter: bit 7 of ins_gt (SF2's flag $20);
//                  the note init clears/sets the voice's bit of flt_rout and republishes $d417 (driver 11 $11b7-$11cc, $165f)
//   INS_HELD       ...in an export cut inside a clip: a note there that goes on with the instrument before it
//                  names it again and selects nothing -- $b0 nn with bit 7 set
//   CMD_FROUTE     c_frout: the filter routing nibble alone (SF2's per-voice mask), the resonance
//                  and the running program's own bits kept (flt_last)
//   SWING          more than one tick length, or a SWING/TEMPO row: the reload reads the table
//                  (else it loads the one length as an immediate, TEMPO_IMM, patched at init)
//   FILTER         a cutoff program exists (the walker and the seize); FILTER_ANY: any voice
//                  seizes, else the owner voice alone (the cpx at chan_tick.own)
//   FILT_ROW_ROUTING  filter_law 3 (GoatTracker's rule): the SETF rows carry their program's routing, no flt_rout merge
//   VOICES_DOWN    every frame runs the voices 3, 2, 1 rather than 1, 2, 3: SID-Wizard's order. Of the notes that
//                  start on one the last to run has the filter, so the lowest voice's does
//   FILT_LAST      the filter block runs after the three channel calls,
//                  which is driver 11's order ($15d0 falls into $15d6) -- SidFactory2's rule, and what
//                  puts a seize on the frame that made it rather than the one after
//   CUT_START      (the Cutoff Offset setting) a cutoff command on the step of a note that
//                  restarts the cutoff program moves every jump of it, the head row's to the Start included,
//                  by the command's distance from the Start (c_cutstart, foff), which the note init clears
//   FX_ON_FETCH / PULSE_SKIP_TICK  GT's -O1 order on the gatetimer frame: the effect runs / the pulse is skipped
//                  -- both GoatTracker's rule
//   FX_ON_HOLD     the effect runs on a hold-event fetch frame alone -- a $7e
//                  hold or a $7f gate-off, the fetches the effect survives -- GT's order there, the default on a
//                  note fetch (the note's init resets the effect anyway); needs PULSE_SKIP_TICK, excludes
//                  FX_ON_FETCH
//   FX_CVIB FX_VIB FX_PORTA   fx 5 / fx 1+4 / fx 2+6 exist (the effect block's entries)
//   WAVE_ACC       the relative wave row accumulates into v_note
//   WAVE_ACC_ROW   only the rows from ACC_ROW on accumulate: the accumulating instruments' programs,
//                  which the packer lays out after every other one
//   VIB_OFFSET     block F: the vibrato lives in a 16-bit offset added at the register write
//   RT_SKIP        1 = GT's tick gate; 0 = the effect and the pulse run on every frame
//   ADSR_SF2       a hard-restarted note's init writes SR, AD, [the command], then the gate
//   GATE_FIRST     GoatTracker's alternative SID write order (altplayer3.s): a note's init writes the
//                  gate right after the firstwave and the instrument's AD, SR after the pointer loads,
//                  and the hard restart writes HR_AD before HR_SR
//   CMD_FXP CMD_FXRESET   GT's 8XY / "000 after 1XY-4XY" handlers (the importer's data path)
//   CMD_RPP CMD_RPF   CMD_RPT's pulse / filter re-points: GT's 9XY / AXY off a note row
//   FREQ_GEN       the blob ships zeros where GT's table goes, and freq_gen, past the blob at GEN_ADDR,
//                  generates it and goes on to init: the first call's entry, init every call after
//   BUF_WRITES     (the Buffered writes setting) every `sta SID` lands in regbuf and play
//                  copies the last call's 25 bytes to the chip before anything else: each register on the same
//                  cycle every frame, one frame later (GT2's full buffering, its mt_copyregs). BUF_UP copies
//                  $d400 up rather than $d418 down -- the envelope after the gate, for the orders that put it there.
//                  BUF_VOICE (the per-voice form) copies no block at the top: each voice's seven registers go out
//                  in one block once its work is done, every frame, the filter's four where they are made -- GT2's
//                  Buffered SID-writes (mt_loadregs). No latency; BUF_UP picks the alternative player's order
//   MULSPEED       (multispeed's Instruments mode) play is called MS_CALLS times
//                  a frame and dispatches: the frame's first call is the frame -- the tick, the sequencer, every
//                  effect -- and the others are passes (msub), the instruments' lanes and their register writes
//                  alone, so the song steps once a frame. MS_VOICES is the voices a pass steps; MS_SCHED narrows
//                  them per pass to the voices whose rate steps on it; MS_VIB steps the Vibrato curve on a pass
//                  (the one effect a pass runs); MS_FILT the cutoff program, with the voice that seized it.
//                  MS_CLASS: the instruments' own lane rates -- a pass steps the rate
//                  classes ms_cls names, and a voice in the class its note latched from the record (ins_rc, or
//                  its own, ms_vc); MS_LANES each walker in its own class (ins_rprof's profile), the wave table
//                  by where the pass enters chan and the pulse at the pass's own gate, so a frame call pays
//                  next to nothing for either
// Zero page: 2 bytes ($fc/$fd), exactly GT's mt_temp1/2 (stream pointer at fetch, effect speed).
#if defined(FX_ON_HOLD) && defined(FX_ON_FETCH)
#error FX_ON_HOLD is form (b) of FX_ON_FETCH: one or the other
#endif
#if defined(FX_ON_HOLD) && !defined(PULSE_SKIP_TICK)
#error FX_ON_HOLD needs PULSE_SKIP_TICK: the pulse entry's tick test is what keeps the pulse and a second fetch off the fetch frame
#endif
#if defined(GATE_FIRST) && defined(ADSR_SF2)
#error GATE_FIRST and ADSR_SF2 are two write orders: one or the other
#endif
#include "c2/c64/c64.s"
#include "c2/mos/6502.s"

#define SIDCHIP $d400        // the chip itself, named apart for BUF_WRITES' copy
#define ZP  $fc
#include "song_defs.inc"     // the axes and BLOB_ADDR, from pack3
#ifndef BUF_WRITES
#define SID $d400            // under BUF_WRITES, SID is the state region's 25-byte buffer instead
#endif
#if !defined(BUF_WRITES) || defined(BUF_VOICE)
#define SIDG $d400           // the filter's and volume's four: on the chip where they are made, unless the
#endif                       //   full copy carries them (BUF_WRITES without BUF_VOICE: the buffer's label)
#if defined(BUF_VOICE) && !defined(BUF_WRITES)
#error BUF_VOICE is a form of BUF_WRITES: the voice's block is copied out of its buffer
#endif
#if (defined(MS_SCHED) || defined(MS_VIB) || defined(MS_FILT)) && !defined(MULSPEED)
#error MS_SCHED, MS_VIB and MS_FILT are MULSPEED's: they steer its passes
#endif
#if defined(MULSPEED) && defined(GLIDE_FUSED)
#error a fused glide is rows of the Vibrato curve, which a pass steps: pack3 refuses the pair
#endif
#if defined(MS_CLASS) && (!defined(MULSPEED) || defined(MS_SCHED))
#error MS_CLASS steers MULSPEED's passes by class, in place of MS_SCHED's voices
#endif
#if defined(MS_LANES) && !defined(MS_CLASS)
#error MS_LANES gates each walker in MS_CLASS's classes
#endif
#ifndef RT_SKIP
#define RT_SKIP 1            // GT's tick gate unless song_defs.inc bound 0
#endif
#if defined(PULSE_SKIP_SEQ) && (RT_SKIP == 0)
#error PULSE_SKIP_SEQ is written for RT_SKIP 1 only
#endif
#if defined(NDL) && defined(SEQ_SPREAD)
#error NDL and SEQ_SPREAD both re-point play's plain-frame branch: one or the other
#endif
#if defined(FILT_INT) && defined(FILT_LO)
#error FILT_INT drops filt_lo, which FILT_LO publishes
#endif
#if defined(FILT_INT) && defined(FILT_PAGES)
#error FILT_INT removes play.r2, which FILT_PAGES re-pages
#endif
#if defined(FETCH_LADDER) && defined(CMD_ESC)
#error FETCH_LADDER is written without CMD_ESC's $bf escape
#endif
#if defined(SEQ_SPREAD) && !defined(SEQ_LATE)
#error SEQ_SPREAD defers a step off the LAST tick; without SEQ_LATE the step is the event's own and its fetch is due at once
#endif
#ifndef BLOB_ADDR
#define BLOB_ADDR $1000        // the tables from the page boundary
#endif
#ifndef PLAYER_ADDR
#define PLAYER_ADDR $0800      // where the code starts (the flat intermediate's one org, so
#endif                         //   the editor and the relocation bind it instead of editing this)

// The state region below the code travels with it. At a fixed address it would sit still when an
// export is relocated, and the export would claim a region that did not move; at $0300/$0400 it
// would also lie on the KERNAL vectors -- $0314/$0315 among them, zeroed by init's state clear.
// Derived from the code's own page so it stays page-aligned however the base's low byte is
// chosen: the state block is indexed by voice, and a page seam inside it costs a cycle in every
// one of those reads. One statement of the rule, evaluated by both assemblers -- binding it from
// the packer as well would be a second.
#ifndef STATE_ADDR
#define STATE_ADDR ((PLAYER_ADDR & $ff00) - $0100)
#endif

// The code paths that gate prefix-decode tests in fetch: any $bx prefix at all, and any after an
// instrument prefix.
#if defined(GLIDE) || defined(GLIDE_FUSED) || defined(ACCENT) || defined(KEYON) || defined(NDL) || defined(NST)
#define PFX3 1
#endif
#if defined(PFX3) || defined(INSTR_ESC)
#define BPFX 1
#endif
#if defined(FX_CVIB) || defined(FX_VIB) || defined(FX_PORTA) || defined(GLIDE) || defined(CMD_BEND) || defined(CMD_BENDP)
#define FX_ANY 1
#endif
#if defined(FX_VIB) || defined(FX_PORTA) || defined(GLIDE) || defined(CMD_BEND)
#define FX_TAILS 1           // freqadd / freqsub: the 16-bit tails fx 2/3/4/6 and the bend share
#endif
#if (defined(CMD_SWING) || defined(CMD_TEMPO)) && !defined(SWING)
#define SWING 1              // a command that re-points the swing table implies the table reload
#endif                       //   (the handlers patch play.swlen)
#if (defined(CMD_BEND) || defined(CMD_BENDP) || (defined(CMD_BENDL) && defined(GLIDE))) && !defined(CMD_FXRESET)
#define CMD_FXRESET 1        // a bend's arrival hands the slot back through c_fxreset (Layered pitch:
#endif                       //   a note's first line takes over its glide through it)
#if (defined(CMD_BEND) || defined(CMD_BENDP) || defined(CMD_BENDL)) && defined(CMD_LOW)
#error CMD_LOW keeps every handler in cmd_page's page; c_bend sits below the effect block
#endif
#if (defined(CMD_ARP) || defined(CMD_ARPM) || defined(ARP_STICKY)) && !defined(ARP_TAB)
#error the ARP command steers the arpeggio's walker, which ARP_TAB assembles
#endif
#if (defined(CMD_ARPCLR) || defined(CMD_ARPCLRM)) && !defined(ARP_STICKY)
#error an empty ARP clears ARP_STICKY's selection; without it the packer lowers it as an ARP
#endif

#if defined(NST_P) && (defined(HR_PULSE_HOLD) || defined(NOHR_PULSE_HOLD))
#define NST_PK 1             // a program the voice's notes leave running waits out the window: its place is kept
#endif

// ---- state: parked below the code, cleared whole by init -----------------------------------
        @ = STATE_ADDR
state_begin:
// block A -- sequencer
v_seqlo:    @ = @ + 1       // the current sequence's address (copied by seqnext)
v_pattptr:  @ = @ + 1
v_trans:    @ = @ + 1
v_olpos:    @ = @ + 1
v_dur:      @ = @ + 1       // ticks left in the current event, counts down to -1 (dec;bmi)
v_newdur:   @ = @ + 1       // decoded duration-1 of the next event
v_newcmd:   @ = @ + 1       // decoded command row (1-based, 0 = none)
            @ = @ + 14
// block B -- decoded event, note, gate, wave
v_newnote:  @ = @ + 1       // 0 gate-off, $7e hold, else note (transposed)
v_newflags: @ = @ + 1       // $80 tie, $10 glide, $20 fused, $40 fused on the second vibrato page (GLIDE_FUSED2)
v_newglide: @ = @ + 1       // glide rate = speed-table index (or the fused curve cursor)
v_instr:    @ = @ + 1       // sticky, written at fetch
v_note:     @ = @ + 1
v_gate:     @ = @ + 1       // $ff / $fe, ANDed into $d404
v_wave:     @ = @ + 1
            @ = @ + 14
// block C -- program cursors and the effect slot
v_waveptr:  @ = @ + 1       // 1-based row, 0 = stopped
v_wavetime: @ = @ + 1
v_pulseptr: @ = @ + 1       // 1-based byte index into ptab, 0 = stopped
v_plleft:   @ = @ + 1
v_fx:       @ = @ + 1
v_param:    @ = @ + 1       // speed index (fx 1-4,6) or curve cursor (fx 5)
v_gt:       @ = @ + 1       // the sounding instrument's gatetimer
            @ = @ + 14
// block D -- register values and effect state
v_freqlo:   @ = @ + 1
v_freqhi:   @ = @ + 1
v_pulselo:  @ = @ + 1
v_pulsehi:  @ = @ + 1
v_vibtime:  @ = @ + 1       // vibrato phase (fx 1/4) or frames left in the curve row (fx 5)
v_vibdelay: @ = @ + 1
v_newacc:   @ = @ + 1       // sustain accent for the next note (0 = none)
            @ = @ + 14
// block E -- per-voice orderlist base, MARK mailbox (host-readable)
v_ollo:     @ = @ + 1
v_olhi:     @ = @ + 1
v_mark:     @ = @ + 1
v_seqhi:    @ = @ + 1
v_gdef:     @ = @ + 1       // per-voice default gatetimer (G_V0..2), used when ins_gt is 0
v_snd:      @ = @ + 1       // the sounding instrument (host readback)
v_newcmd2:  @ = @ + 1       // CMD2: the next event's second command row (1-based, 0 = none)
            @ = @ + 14
#ifdef VIB_OFFSET
// block F -- VIB_OFFSET only: the write-time vibrato offset
v_viblo:    @ = @ + 1       // signed 16-bit, added to v_freqlo/hi at the register write
v_vibhi:    @ = @ + 1
            @ = @ + 19
#endif
#ifdef GATE_TICK
// block G -- GATE_TICK only: the gate mask a $7f / $b4 decoded at the fetch, made pending at the tick,
// applied on the frame after it
v_newgate:  @ = @ + 1       // $fe gate-off / $ff key-on / 0 none (the fetch writes it)
v_gatepend: @ = @ + 1       // the same, moved here by the tick frame; play's reload path applies it the frame after
            @ = @ + 19
#endif
#if defined(INS_ROUTE) || defined(GATE_ON_TICK) || defined(GOFF_LATE)
// block H -- INS_ROUTE: the fetch's instrument prefix marks the event (SF2's "instrument selected",
// $1795,X bit 7), the note init applies the record's routing flag on that mark alone
#ifdef INS_ROUTE
v_newins:   @ = @ + 1       // nonzero = this event carried an instrument prefix
#endif
#ifdef GATE_ON_TICK
v_newgate:  @ = @ + 1       // GATE_ON_TICK: the mask a $7f / $b4 decoded at the fetch, for its tick, 0 none
#endif
#ifdef GOFF_LATE
v_goff:     @ = @ + 1       // GOFF_LATE: the gate-off the frame ahead of the note has to make: 0 none, $01 the
                            //   gate's, $81 a hard restart's
#endif
            @ = @ + 14      // one variable at X = 0 / 7 / 14: 15 bytes, 17 with all three
#endif
#if defined(FX_VIB) || defined(CMD_VIBSET)
// block I -- FX_VIB: the voice's Vibrato: the depth byte the note init or
// c_vibset gives it, and the step vibstep caches from it -- the depth itself, or the note's semitone
// scaled when the depth follows the note. Its rate (leg - 2, the phase machine's compare value) is
// v_param, and the "follows" flag is bit 7 of v_vibdelay. (CMD_VIBSET binds FX_VIB in any song
// pack3 lowers; a build with every code path forced on has the handler without the effect)
v_vdepth:   @ = @ + 1
v_vstlo:    @ = @ + 1       // the step, 16-bit; a following depth is (freq[n+1] - freq[n]) >> k x m/8
v_vsthi:    @ = @ + 1
#ifdef NST
v_nst:      @ = @ + 1       // NST: the voice's Note start switches (block N in a song with no Vibrato)
#ifdef NST_PK
v_pulsekp:  @ = @ + 1       // NST_PK: where a window stopped the pulse program
#endif
#endif
            @ = @ + 14      // three variables at X = 0 / 7 / 14: 17 bytes, 18 under NST, 19 with v_pulsekp
#endif
#ifdef ARP_TAB
// block J -- ARP_TAB only: the second pitch program's cursor, its dwell and who owns the write
v_arpptr:   @ = @ + 1       // 1-based row in atab, 0 = this record has no arp program
v_arptime:  @ = @ + 1       // frames left on the row, counts down to -1 (dec;bpl), as v_plleft does
v_arpspd:   @ = @ + 1       // the record's ins_arpspd: frames-1 a row, reloaded at every step
v_arpoff:   @ = @ + 1       // the offset its current row carries, added to the base note
v_arpown:   @ = @ + 1       // the note column of the last row that stated one: $80 (relative 0,
                            //   the base note) = the arp's to write, anything else the wave's
#ifdef ARP_STICKY
v_arpsel:   @ = @ + 1       // ARP_STICKY: the arpeggio an ARP selected for the voice's notes (its first
v_arpsspd:  @ = @ + 1       //   row in atab, 0 = each record's own), and its frames-1 a row
            @ = @ + 14      // seven variables at X = 0 / 7 / 14: still 21 bytes
#else
            @ = @ + 16
#endif
#endif
#if defined(CMD_BEND) || defined(CMD_BENDP)
// block K -- the bend lines: the frequency a bend slides toward, copied whole from its speed-table
// entry by c_bend so fx_bend compares against the voice's own bytes (from its record by c_bendpu/pd,
// so a re-interned record cannot move where a running line lands)
v_btlo:     @ = @ + 1
v_bthi:     @ = @ + 1
#ifdef CMD_BENDP
v_bpslo:    @ = @ + 1       // the step, 8.8 register units a call
v_bpshi:    @ = @ + 1
v_bpcnt:    @ = @ + 1       // the calls left: the one that takes it to 0 lands
v_bpfrac:   @ = @ + 1       // the frequency's fraction byte, below v_freqlo
#endif
            @ = @ + 14      // two variables at X = 0 / 7 / 14: 16 bytes (six under CMD_BENDP: 20)
#endif
#ifdef CMD_BENDL
// block L -- Layered pitch: a bend line as an offset of its own, added to the frequency
// at the register write, so the vibrato, the effect commands and the pitch program keep v_freqlo/hi
// and go on moving under it
v_blmode:   @ = @ + 1       // 0 no offset, 1 holding it, 2 walking it
v_blofr:    @ = @ + 1       // the offset, 16.8, from the frequency the note's line is measured from
v_bllo:     @ = @ + 1
v_blhi:     @ = @ + 1
v_blrfr:    @ = @ + 1       // the rate, 16.8 signed, added every call but a tick's own
v_blrlo:    @ = @ + 1
v_blrhi:    @ = @ + 1
v_bltlo:    @ = @ + 1       // the offset the line lands on
v_blthi:    @ = @ + 1
v_blclo:    @ = @ + 1       // the calls left, 16-bit: the one that takes them to 0 lands
v_blchi:    @ = @ + 1
            @ = @ + 14      // eleven variables at X = 0 / 7 / 14: 25 bytes
#endif
#ifdef NDL
// block M -- NDL only: a late note (fetch.bndl). Its gatetimer is aimed at its late fetch's frame, so the
// voice's own fetch test finds it; the gatetimer it was due by is kept beside it
v_ndl:      @ = @ + 1       // 0 on time; else $80 fetched, $40 past its tick, low five bits the frames
                            //   late -- past the tick, the frames left
v_ndlg:     @ = @ + 1       // the gatetimer the fetch was due by: the outgoing note's
            @ = @ + 14      // two variables at X = 0 / 7 / 14: 16 bytes
#endif
#ifdef MS_CLASS
// block R -- MS_CLASS: the rate classes a voice's walkers step in, bits a pass's set (ms_now) is tested
// against, latched by the note init from the record ($80 there: the voice's own class, ms_vc) and
// seeded with the voice's own before its first note (msseed)
v_rc:       @ = @ + 1       // every walker's (MS_CLASS), any walker's (MS_LANES): the voice's test on a pass
#ifdef MS_LANES
v_rw:       @ = @ + 1       // MS_LANES: the wave table's -- Waveform and Pitch
v_rp:       @ = @ + 1       //   the pulse program's
v_rv:       @ = @ + 1       //   the Vibrato curve's
#ifdef ARP_TAB
v_ra:       @ = @ + 1       //   the arpeggio's
#endif
v_rf:       @ = @ + 1       //   the cutoff program's, which the seize takes
#endif
            @ = @ + 14      // one variable at X = 0 / 7 / 14: 15 bytes (five under MS_LANES, six with ARP_TAB: 19, 20)
#endif
#if defined(NST) && !defined(FX_VIB) && !defined(CMD_VIBSET)
// block N -- NST, where there is no block I: what the voice's notes leave running or do without
v_nst:      @ = @ + 1
#ifdef NST_PK
v_pulsekp:  @ = @ + 1       // NST_PK: where a window stopped the pulse program
#endif
            @ = @ + 14      // one variable at X = 0 / 7 / 14: 15 bytes, 16 with v_pulsekp
#endif
speed_counter: @ = @ + 1
swing_idx:     @ = @ + 1
filt_lo:       @ = @ + 1    // cutoff fraction (the audible byte is play.fcut's immediate)
#ifdef CUT_START
foff:          @ = @ + 1    // CUT_START: what the restarting note's jumps add, its Start's move
#endif
tmp:           @ = @ + 1
#ifdef CALCSPEED
cs_shift:      @ = @ + 1    // CALCSPEED: a note-relative slide rate's shift count
#endif
#ifdef FX_VIB
vs_t:          @ = @ + 2    // vibstep's scratch: the step's shifted copy the mantissa adds
#endif
#ifdef SEQ_SPREAD
seq_p2:        @ = @ + 1    // SEQ_SPREAD: voice 3's orderlist step, waiting for the tick's first plain frame
#ifdef SEQ_SPREAD2
seq_p1:        @ = @ + 1    //   and voice 2's
#endif
#endif
#if defined(CMD_FROUTE) || defined(INS_ROUTE)
flt_last:      @ = @ + 1    // CMD_FROUTE / INS_ROUTE: the last SETF row's own byte (res | the program's bits)
#endif
#if defined(CMD_FILTER) || defined(CMD_FROUTE) || defined(INS_ROUTE)
flt_rout:      @ = @ + 1    // the sticky routing nibble: init, CMD_FILTER write it
#endif
#ifdef MULSPEED
ms_i:          @ = @ + 1    // MULSPEED: the passes left in this frame -- 0 makes the next call a frame
ms_save:       @ = @ + 1    //   speed_counter, parked across a pass
ms_live:       @ = @ + 1    //   the voices this frame's passes may step: seeded by the frame, a note init clears its own
ms_set:        @ = @ + 1    //   a pass's voices, shifted out one at a time
#ifdef MS_FILT
ms_fv:         @ = @ + 1    // MS_FILT: the voice bit the cutoff program steps with -- the seizing voice's, 0 = none
#endif
#ifdef MS_CLASS
ms_now:        @ = @ + 1    // MS_CLASS: the rate classes this pass steps (ms_cls, by ms_i)
#ifdef MS_FILT
ms_fc:         @ = @ + 1    //   the classes the cutoff program steps in: the seizing walker's
#endif
#endif
#endif
#ifdef BUF_WRITES
regbuf:                     // BUF_WRITES: the 25 registers the next call copies to the chip. Last in the
SID:                        //   region, so the clear zeroes it -- the first copy is silent, as GT2's
#ifndef BUF_VOICE           //   zero-filled ghostregs are -- and no other state byte moves. Under
SIDG:                       //   BUF_VOICE the filter's four go to the chip and never land here
#endif
               @ = @ + 25
#endif
state_end:

        @ = PLAYER_ADDR
// ---- init: clear the state, seed the operands the song's commands move, seat the voices ----
init:
        lda #0
        ldx #0
:       sta state_begin,x
        inx
        cpx #(state_end-state_begin)
        bne -
#ifdef FILTER
        sta play.fstep+1
        sta play.ftime+1
#endif
#if defined(FILTER) || defined(CMD_CUTOFF)
        sta play.fcut+1              // or a second init republishes the last cutoff
#endif
        sta SIDG+$15
        // The operands the song's own commands move: seeded here so a second init restarts them.
        // A dropped seed can hide on a fresh image (.fvol assembles as $0f, often the song's own
        // volume too) and show only on a restart. The constants nothing moves are assembled where
        // they are read (fetch.hrad/.hrsr/.fnh, chan_tick.fnh2/.own), and nothing stores to them.
        lda #SONG_FILTER
        sta play.fctl+1
#if defined(CMD_FILTER) || defined(CMD_FROUTE) || defined(INS_ROUTE)
        and #$0f
        sta flt_rout                 // the song's routing, until a CMD_FILTER moves it
#endif
        lda #SONG_TYPE
        sta play.ftype+1
        lda #SONG_VOL
        sta play.fvol+1
        lda #START_LEAD+1            // the first tick comes after the frames its notes are fetched on, as any
        sta speed_counter            //   other does: they get their hard restart however soon `play` is called
#ifdef SWING
        lda #(swing_tabs+SWING0)&255 // the initial table's low byte (all tables in one page)
        sta play.swld+1
        lda #SWING0_LEN
        sta play.swlen+1
#else
        lda swing_tabs+SWING0        // TEMPO_IMM: the one tick length minus 1
        sta play.swld+1
#endif
#ifdef START_ROWS
        // The start point: an export that begins at the loop's start runs
        // the sticky command rows in force there, as the editor's seek replays them -- a voice's offset
        // and a row each, `apply_cmd` running the row as a tick would
        ldy #0
.strow: lda start_rows,y
        bmi .stend                   // $ff past the last
        tax
        tya
        pha
        lda start_rows+1,y
        tay
        jsr apply_cmd
        pla
        tay
        iny
        iny
        bne .strow
.stend:
#endif
#ifdef START_PHASE
        lda #START_PHASE             // ...and the swing on the step it stood on there
        sta swing_idx
#endif
        // voice 0
        ldx #0
        lda #(ol0)&255
        sta v_ollo,x
        lda #(ol0)>>8
        sta v_olhi,x
        lda #$ff
        sta v_gate,x
        lda #G_V0                    // this voice's default gatetimer
        sta v_gt,x
        sta v_gdef,x
#ifdef MS_CLASS
        jsr msseed                   // MS_CLASS: the voice's own rate class, before the fetch can start a walker
#endif
        jsr seqnext                  // orderlist -> sequence
#ifdef START_HELD0
        jsr fetch
        dec v_dur,x                  // START_HELD: the event is read, and the tick's dec takes it up all the same
#endif
        // voice 1
        ldx #7
        lda #(ol1)&255
        sta v_ollo,x
        lda #(ol1)>>8
        sta v_olhi,x
        lda #$ff
        sta v_gate,x
        lda #G_V1
        sta v_gt,x
        sta v_gdef,x
#ifdef MS_CLASS
        jsr msseed
#endif
        jsr seqnext
#ifdef START_HELD1
        jsr fetch
        dec v_dur,x
#endif
        // voice 2
        ldx #14
        lda #(ol2)&255
        sta v_ollo,x
        lda #(ol2)>>8
        sta v_olhi,x
        lda #$ff
        sta v_gate,x
        lda #G_V2
        sta v_gt,x
        sta v_gdef,x
#ifdef MS_CLASS
        jsr msseed
#endif
#if defined(START_STATE) || defined(START_PLAY) || defined(START_CHIP) || defined(START_HELD2)
        jsr seqnext
#ifdef START_HELD2
        jsr fetch
        dec v_dur,x
#endif
        // The start point again: what playing the song to it leaves and the above does not, as far as it
        // is heard -- a sweep still running, the width and the pitch a later note starts from, the note a
        // key on opens again
#ifdef START_STATE
        ldy #START_STATE
:       ldx start_at-1,y
        lda start_to-1,y
        sta state_begin,x
        dey
        bne -
#endif
#ifdef START_PLAY
        ldy #START_PLAY
:       ldx play_at-1,y
        lda play_to-1,y
        sta play,x
        dey
        bne -
#endif
#ifdef START_CHIP
        ldy #START_CHIP
:       ldx chip_at-1,y
        lda chip_to-1,y
        sta SID,x
        dey
        bne -
#endif
        rts
#else
        jmp seqnext
#endif

// ---- play: filter first (GT 626-700), then the frame class, then three channel calls ----------
//
// FILT_LAST puts the filter block after the three calls instead,
// which is driver 11's own order ($15d0's DEX falls into the filter step at $15d6). The order is
// what decides the seize frame: a trigger sets the program mid-frame, so with the block first the
// seize is not seen until the next frame, and with it last the seize's own frame walks it. Driver
// 11 publishes the held cutoff on that frame and steps from the next ($1644 sets $40 and falls
// into the publish), which is exactly what the `Seed::Hold` head row spends a frame saying -- so
// under FILT_LAST the head row lands where SF2 puts its hold and row 0 lands on SF2's frame.
play:
#if defined(BUF_WRITES) && !defined(BUF_VOICE)
#ifdef BUF_UP
        ldx #(256-25)                // BUF_WRITES: the last call's 25 registers go out before any of this
.bufup: lda regbuf-(256-25),x        //   call's work, so each lands on the same cycle every frame (GT2's
        sta SIDCHIP-(256-25),x       //   mt_copyregs). BUF_UP: $d400 up to $d418, the envelope after the
        inx                          //   gate, X running $e7..$ff
        bne .bufup
#else
        ldx #24                      // $d418 down to $d400, GT2's own order: the envelope before the gate
.bufdn: lda regbuf,x
        sta SIDCHIP,x
        dex
        bpl .bufdn
#endif
#endif
#ifdef MULSPEED
        dec ms_i                     // MULSPEED: the frame's first call, then MS_CALLS-1 passes. After the
        bmi .msf                     //   buffer's copy, which every call makes, and before anything that
        jmp msub                     //   reads the frame's counter
.msf:   lda #MS_CALLS-1
        sta ms_i
        lda #MS_VOICES
        sta ms_live
#endif
#ifdef FILT_LAST
        jmp .frame
#endif
#if defined(MS_FILT) && !defined(FILT_LAST)
        jsr .filt                    // MS_FILT: the block is a routine, since a pass runs it too (+15 c a frame)
        jmp .frame
#endif
.filt:
#ifdef FILTER
.fstep: ldy #0                       // 1-based byte index into ftab, 0 = stopped
        beq .fdone
.ftime: lda #0                       // frames left in the current ramp row
        bne .fmod
.r1:    lda ftab-1,y                 // (.r1/.r2/.r3/.r5 + .fset/.fnext/.fjump: the seven reads FILT_PAGES re-pages)
        beq .fset                    // $00 v   : set cutoff
        bmi .fsetf                   // $8x ctl : set passband + res/routing
        sta .ftime+1                 // n dlo dhi : new ramp row
.fmod:  clc
#ifndef FILT_INT
.r2:    lda ftab,y
        adc filt_lo
        sta filt_lo
#endif                               // FILT_INT: GT's ramps are whole steps, every dlo is 0
.r3:    lda ftab+1,y
        adc .fcut+1
        sta .fcut+1
        dec .ftime+1
        bne .fdone
        iny
        iny
        iny
        bne .fnext                   // always
.fset:  lda ftab,y
#ifdef CUT_START
        clc                          // CUT_START: a jump moves with the note's Start (foff, 0 unless a
        adc foff                     //   cutoff command stood on its step), wrapping as the byte does
#endif
        sta .fcut+1
#ifdef FILT_LO
.r6:    lda ftab+1,y                 // FILT_LO: a Set row is `$00 v lo` and brings its low byte, so a
        sta filt_lo                  //   Set that holds keeps its $d415 bits (+1 byte a Set row,
        iny                          //   +4 c a Set frame)
#else
#ifndef FILT_INT
        lda #0                       //   (FILT_INT: filt_lo is never written, so it is never cleared)
        sta filt_lo
#endif
#endif
        iny
        iny
        bne .fnext                   // always
.fsetf: asl
        sta .ftype+1
.r5:    lda ftab,y                   // res nibble (| the routing baked at pack time, unless...)
#if defined(CMD_FROUTE) || defined(INS_ROUTE)
        sta flt_last                 // CMD_FROUTE / INS_ROUTE: the row's own byte, for a later mask change (+4 c per SETF row)
#endif
#if (defined(CMD_FILTER) || defined(CMD_FROUTE) || defined(INS_ROUTE)) && !defined(FILT_ROW_ROUTING)
        ora flt_rout                 // ...CMD_FILTER: the routing is runtime-sticky (+4 c per SETF row)
#endif                               // FILT_ROW_ROUTING (filter_law 3, GoatTracker's rule): the SETF row
                                     //   carries its program's routing; a CMD_FILTER holds only until the next one
        sta .fctl+1
        iny
        iny
        tya
        sta .fstep+1
        jmp .fstep                   // the row after a SETF runs in the same frame (GT 644-651)
.fnext: lda ftab-1,y                 // look-ahead: no frame ever lands on a jump or stop row
        cmp #$7f
        beq .fjump
        cmp #$ff
        bne .fstore
        ldy #0
        beq .fstore
.fjump: lda ftab,y
        tay
.fstore:
        tya
        sta .fstep+1
.fdone:
#endif
.fcut:  lda #0
        sta SIDG+$16
#ifdef FILT_LO
        lda filt_lo                  // FILT_LO: $d415, the cutoff's low three bits.
        lsr                          //   Driver 11 publishes (v >> 1) & 7 of its 12-bit value, and the
        lsr                          //   importer's x16 scaling leaves v's bits 3-1 in filt_lo's top
        lsr                          //   three (18 c a call, bound only where a program has a fraction)
        lsr
        lsr
        sta SIDG+$15
#endif
.fctl:  lda #0
        sta SIDG+$17
.ftype: lda #0
.fvol:  ora #$0f
        sta SIDG+$18
#if defined(FILT_LAST) || defined(MS_FILT)
        rts
#endif
.frame:
        // frame class: one global tick counter (all three voices share the tempo)
        dec speed_counter
        beq .tick
.bplop: bpl .plain                   // (SEQ_SPREAD re-points this branch at .sp2 for one frame)
#ifdef SWING
        ldy swing_idx                // reload: swing table of frames-1 per tick, phase index
.swld:  lda swing_tabs,y
        sta speed_counter
        iny
.swlen: cpy #2
        bcc +
        ldy #0
:       sty swing_idx
#else
.swld:  lda #0                       // TEMPO_IMM: one tick length, patched at init (-19 c per reload)
        sta speed_counter
#endif
#ifdef NDL
.nrl:   lda ndl_reload               // NDL: a dead load (4 c a reload) that a late note's tick makes a `jsr`
#endif                               //   -- its count starts here, the frame after its tick
#ifdef GATE_TICK
        lda v_gatepend               // GATE_TICK: the $7f / $b4 mask a tick made pending lands here, on
        beq .gp1                     //   the reload path -- the frame after every tick. Applied at
        sta v_gate                   //   chan_tick's head instead, it would wait for the next tick, and
        lda #0                       //   an event tick would overwrite it first. 21 c on the reload
        sta v_gatepend               //   frame when nothing is pending
.gp1:   lda v_gatepend+7
        beq .gp2
        sta v_gate+7
        lda #0
        sta v_gatepend+7
.gp2:   lda v_gatepend+14
        beq .gp3
        sta v_gate+14
        lda #0
        sta v_gatepend+14
.gp3:
#endif
.plain:                              // (.pc0-.pc2, by the voice: NDL's ndl_patch points a voice's call at chan_late)
#ifdef VOICES_DOWN
        ldx #14                      // VOICES_DOWN: voice 3 first and voice 1 last
.pc2:   jsr chan
#else
        ldx #0
.pc0:   jsr chan
#endif
#ifdef BUF_VOICE
#ifdef VOICES_DOWN
        ldx #14
#else
        ldx #0
#endif
        jsr vflush
#endif
        ldx #7
.pc1:   jsr chan
#ifdef BUF_VOICE
        ldx #7
        jsr vflush
#endif
#ifdef VOICES_DOWN
        ldx #0
.pc0:
#else
        ldx #14
.pc2:
#endif
#if defined(FILT_LAST) || defined(BUF_VOICE)
        jsr chan
#else
        jmp chan
#endif
#ifdef BUF_VOICE
#ifdef VOICES_DOWN
        ldx #0
#else
        ldx #14
#endif
#ifdef FILT_LAST
        jsr vflush
#else
        jmp vflush
#endif
#endif
#ifdef FILT_LAST
        jmp .filt                    // FILT_LAST: the block is below, so the last call returns here
#endif
#ifdef NDL
.ndlp:  jmp ndl_count                // NDL: .bplop's target while a late note counts
#endif
#ifdef SEQ_SPREAD
.sp2:   lda #(.plain - (.bplop + 2)) & 255   // SEQ_SPREAD: the deferred steps, on the first plain frame
        sta .bplop+1                         //   after a tick; seqspread aimed the branch here
#ifdef SEQ_SPREAD2
        lda seq_p1
        beq .sp3
        ldx #7
        jsr seqnext
        lda #0
        sta seq_p1
.sp3:
#endif
        lda seq_p2
        beq .plain
        ldx #14
        jsr seqnext
        lda #0
        sta seq_p2
        jmp .plain
#endif
.tick:
#ifdef VOICES_DOWN
        ldx #14
#else
        ldx #0
#endif
        jsr chan_tick
#ifdef BUF_VOICE
#ifdef VOICES_DOWN
        ldx #14
#else
        ldx #0
#endif
        jsr vflush
#endif
        ldx #7
        jsr chan_tick
#ifdef BUF_VOICE
        ldx #7
        jsr vflush
#endif
#ifdef VOICES_DOWN
        ldx #0
#else
        ldx #14
#endif
#ifdef FILT_LAST
        jsr chan_tick
#ifdef BUF_VOICE
#ifdef VOICES_DOWN
        ldx #0
#else
        ldx #14
#endif
        jsr vflush
#endif
        jmp .filt
#else
#ifdef BUF_VOICE
        jsr chan_tick
#ifdef VOICES_DOWN
        ldx #0
#else
        ldx #14
#endif
        jmp vflush
#else
        jmp chan_tick
#endif
#endif

#ifdef BUF_VOICE
// ---- BUF_VOICE: one voice's seven registers in one block once its work is done -------------------
//
// GoatTracker 2's Buffered SID-writes (its mt_loadregs): every frame, all
// seven, in its order -- AD SR PWlo PWhi Flo Fhi CTL, or under BUF_UP its alternative player's CTL Flo
// Fhi PWlo PWhi AD SR, the envelope after the gate. X is the voice.
vflush:
#ifdef BUF_UP
        lda regbuf+4,x
        sta SIDCHIP+4,x
        lda regbuf+0,x
        sta SIDCHIP+0,x
        lda regbuf+1,x
        sta SIDCHIP+1,x
        lda regbuf+2,x
        sta SIDCHIP+2,x
        lda regbuf+3,x
        sta SIDCHIP+3,x
        lda regbuf+5,x
        sta SIDCHIP+5,x
        lda regbuf+6,x
        sta SIDCHIP+6,x
#else
        lda regbuf+5,x
        sta SIDCHIP+5,x
        lda regbuf+6,x
        sta SIDCHIP+6,x
        lda regbuf+2,x
        sta SIDCHIP+2,x
        lda regbuf+3,x
        sta SIDCHIP+3,x
        lda regbuf+0,x
        sta SIDCHIP+0,x
        lda regbuf+1,x
        sta SIDCHIP+1,x
        lda regbuf+4,x
        sta SIDCHIP+4,x
#endif
        rts
#endif

#ifdef NDL
// ---- NDL: a late note's count to its init, which runs as the voice's own tick frame (chan_late) ------
// A frame at a time from the reload after its tick (play.nrl, which the tick made a `jsr`), then on each
// plain frame (play's plain-frame branch, aimed at ndl_count while one counts): frame N after the tick is
// the init's. X and Y clobbered (.plain sets X for each voice)
ndl_reload:
        lda #$ad                     // the hook back to its dead load (`lda abs`)
        sta play.nrl
ndl_all:
        ldx #0
.nav:   lda v_ndl,x
        and #$40
        beq .nan                     // on time, or not yet past its tick (past it, frames are left: its
        jsr ndl_tick                 //   init clears it the frame they run out)
.nan:   txa
        clc
        adc #7
        tax
        cmp #21
        bne .nav
        rts

// play's plain-frame branch while a late note counts: the count, and the branch back to .plain unless
// a voice counts on (ndl_tick aims it again)
ndl_count:
        lda #(play.plain - (play.bplop + 2)) & 255
        sta play.bplop+1
        jsr ndl_all
        jmp play.plain

// One frame of a late note's count (X = the voice). At 0 its init is this frame: its call in play's
// .plain goes to chan_late. Unfetched with g frames left, its late fetch is this frame: the voice's own
// fetch test finds the gatetimer at this frame's counter
ndl_tick:
        dec v_ndl,x                  // the low five bits: the frames left, never 0 on entry
        lda v_ndl,x
        and #$1f
        bne .ntk
        lda #(chan_late)&255
        ldy #(chan_late)>>8
        jmp ndl_patch
.ntk:   cmp v_ndlg,x                 // (a note fetched by its tick never has g left: N <= g, so fewer)
        bne .nta
        lda speed_counter
        sta v_gt,x
.nta:   lda #(play.ndlp - (play.bplop + 2)) & 255
        sta play.bplop+1
        rts

// A late note's init frame: the voice's call in play's .plain goes to A/Y (chan_late), and back to chan
// after it. X = the voice
ndl_patch:
        cpx #7
        bcc .pv0
        beq .pv1
        sta play.pc2+1
        sty play.pc2+2
        rts
.pv1:   sta play.pc1+1
        sty play.pc1+2
        rts
.pv0:   sta play.pc0+1
        sty play.pc0+2
        rts

// A late note's init, as its tick frame would have run it: the call restored, its gatetimer back, and
// its tick's event with speed_counter 0 for the voice's own frame -- so the tick-0 rules (no effect, no
// fetch test) are its frame's, whichever frame it lands on. X = the voice
chan_late:
        lda #(chan)&255
        ldy #(chan)>>8
        jsr ndl_patch
        lda #0
        sta v_ndl,x
        lda v_ndlg,x                 // a tie or a glide keeps it (a note's init sets its own)
        sta v_gt,x
        lda speed_counter
        pha
        lda #0
        sta speed_counter
        jsr chan_tick.event
        pla
        sta speed_counter
        rts
#endif

#ifdef MULSPEED
// ---- MULSPEED: a pass --------------------------------------------------------------------------
// A frame's later calls: the instruments' lanes and their register writes, nothing else -- no tick,
// no sequencer, no fetch, no trigger, and of the effect slot only the Vibrato curve (MS_VIB).
// speed_counter is parked at $ff, which no gatetimer holds (every fetch test misses) and no frame
// call's counter is, so `bmi` on it is "a pass" wherever chan reads it.
msub:   lda speed_counter
        sta ms_save
        lda #$ff
        sta speed_counter
#ifdef MS_CLASS
        ldy ms_i                     // MS_CLASS: the rate classes this pass steps
        lda ms_cls,y
        sta ms_now
#endif
#ifdef MS_SCHED
        ldy ms_i                     // MS_SCHED: the voices whose rates step on this pass
        lda ms_sched,y
        and ms_live
#else
        lda ms_live
#endif
#if defined(MS_FILT) && !defined(FILT_LAST)
        sta ms_set                   // MS_FILT: the cutoff program steps with the voice that seized it,
        and ms_fv                    //   before the voices as the frame runs it
        beq .nf
#ifdef MS_CLASS
        lda ms_now                   // MS_CLASS: in the class the seize took
        and ms_fc
        beq .nf
#endif
        jsr play.filt
.nf:    lda ms_set
#endif
        lsr
        sta ms_set
        bcc .v1
#ifdef MS_CLASS
        lda v_rc                     // MS_CLASS: a voice with no walker in this pass's classes steps
        and ms_now                   //   nothing and writes nothing
        beq .v1
#endif
        ldx #0
#ifdef MS_LANES
        jsr msent
#else
        jsr chan
#endif
#ifdef BUF_VOICE
        ldx #0
        jsr vflush
#endif
.v1:    lsr ms_set
        bcc .v2
#ifdef MS_CLASS
        lda v_rc+7
        and ms_now
        beq .v2
#endif
        ldx #7
#ifdef MS_LANES
        jsr msent
#else
        jsr chan
#endif
#ifdef BUF_VOICE
        ldx #7
        jsr vflush
#endif
.v2:    lsr ms_set
        bcc .v3
#ifdef MS_CLASS
        lda v_rc+14
        and ms_now
        beq .v3
#endif
        ldx #14
#ifdef MS_LANES
        jsr msent
#else
        jsr chan
#endif
#ifdef BUF_VOICE
        ldx #14
        jsr vflush
#endif
.v3:
#if defined(MS_FILT) && defined(FILT_LAST)
#ifdef MS_SCHED
        ldy ms_i                     // MS_FILT under FILT_LAST: after the voices, as the frame runs it
        lda ms_sched,y
        and ms_live
#else
        lda ms_live
#endif
        and ms_fv
        beq .nf
#ifdef MS_CLASS
        lda ms_now
        and ms_fc
        beq .nf
#endif
        jsr play.filt
.nf:
#endif
        lda ms_save
        sta speed_counter
        rts
#ifdef MS_LANES
// MS_LANES: a pass enters chan where its walkers start -- the whole channel where the wave table
// steps (or the arpeggio, which then gates the wave table itself, at .arpdone), from .wavedone where
// neither does -- so a frame call pays no gate for them. X is the voice.
msent:
#ifdef ARP_TAB
        lda v_ra,x
        and ms_now
        bne .all
#endif
        lda v_rw,x
        and ms_now
#ifdef ARP_TAB
        bne .walk
#else
        bne .all
#endif
        jmp chan.wavedone
#ifdef ARP_TAB
.walk:  jmp chan.walk
#endif
.all:   jmp chan
#endif
#ifdef MS_CLASS
// MS_CLASS: a voice's walkers in its own class until its first note latches an instrument's, so a
// walker a command starts before that note steps at the voice's rate, as a lane with no rate of its
// own does. From init, X the voice.
msseed: lda ms_vc,x
        sta v_rc,x
#ifdef MS_LANES
        sta v_rw,x
        sta v_rp,x
        sta v_rv,x
#ifdef ARP_TAB
        sta v_ra,x
#endif
        sta v_rf,x
#endif
        rts
#endif
#endif

// ---- channel routine, plain frame (GT mt_waveexec .. mt_loadregs) ----------------------------
chan:
#ifdef ARP_TAB
        // The second pitch program (song::ARP_SLOT): SF2's T3 arpeggio. It advances on every
        // frame the voice plays, as driver 11's effect step does ($14a2 `DEC $17b6,X / BPL`,
        // reached from the dispatcher whatever the wave table's row holds), and it owns the
        // frequency only where the wave table's note column is 0 ($153e's `BEQ $155a`, which
        // takes the frequency the arpeggio wrote to $17c8/$17cb). Two sites, because the frame
        // the arp owns is decided by a row this block has not read yet: the advance writes when
        // it steps while already owning, and the walker's note-column row writes when ownership
        // arrives. Neither writes on a frame where nothing moved -- a delay row holds a note for
        // as long as it likes, and recomputing the same frequency under it would cost more than
        // the whole walker.
        ldy v_arpptr,x               // 1-based: atab-1,y is the row the voice is on
        beq .arpdone
        dec v_arptime,x
        bpl .arpdone                 // still dwelling: the row stands, and nothing to write
        lda v_arpspd,x
        sta v_arptime,x
        iny
        lda atab-1,y                 // the row stepped onto
        cmp #$7f                     // the pool's jump marker; its next byte is the destination
        bne .arpstore
        lda atab,y
        tay
.arpstore:
        tya                          // the cursor first, so the row is read once -- through it --
        sta v_arpptr,x               //   whether or not the jump above moved it
        lda atab-1,y
        sta v_arpoff,x               // the offset the base note now carries, and A still holds it
        ldy v_arpown,x               // $80 = the row standing over this frame is relative-0, i.e.
        cpy #$80                     //   the base note, which is the arp's to write. Anything else
        bne .arpdone                 //   -- an absolute row, a nonzero relative one -- is the wave
        clc                          //   table's, and this step is silent until a row hands it back
        adc v_note,x
        and #$7f
        tay
        lda freq_lo,y
        sta v_freqlo,x
        lda freq_hi,y
        sta v_freqhi,x
.arpdone:
#ifdef MS_LANES
        lda speed_counter            // MS_LANES: a pass that came in for the arpeggio walks the wave
        bpl .walk                    //   table only in the wave table's own class
        lda v_rw,x
        and ms_now
        beq .wavedone
.walk:
#endif
#endif
        ldy v_waveptr,x
        beq .wavedone
        lda wtab_l-1,y
        cmp #$10
        bcs .nodelay                 // 0-15 = delay (row lasts n+1 frames), else waveform+$10
        cmp v_wavetime,x
        beq .nochange
        inc v_wavetime,x
        bne .wavedone                // always
.nodelay:
        sbc #$10
        sta v_wave,x
.nochange:
        lda wtab_l,y                 // look ahead: next row a jump?
        cmp #$ff
        iny
        tya
        bcc .nojump
        clc
        lda wtab_r-1,y               // jump target (0 = stop)
.nojump:
        sta v_waveptr,x
        lda #0
        sta v_wavetime,x
        lda wtab_r-2,y               // this row's note column: 0 keep, $80+ relative, else absolute
#ifdef ARP_TAB
        beq .wavedone                // a row that states no note leaves ownership where it was:
        sta v_arpown,x               //   it is the last row that stated one that decides, and a
        bne .wavefreq                //   delay frame reads no note column at all
#else
        bne .wavefreq
#endif
.wavedone:
        lda speed_counter
#ifdef MULSPEED
        bmi .msx                     // MULSPEED: a pass runs no fetch test and no effect but the Vibrato curve
#endif
#if RT_SKIP
#if defined(PULSE_SKIP_SEQ) && defined(FX_ON_FETCH)
        beq pulse.t0                 // PULSE_SKIP_SEQ: tick 0 tests for GT's sequencer frame first
#elif defined(PULSE_SKIP_SEQ)
        beq .t0                      // PULSE_SKIP_SEQ, low rastertime's order: the same test, below the dispatch
#else
        beq pulse.pgo                // no continuous effect on tick 0 (GT -R1), and no fetch test
#endif
#endif                               //   either: the gatetimer is never 0 (pack3 refuses g = 0), so
                                     //   every `cmp v_gt,x` between here and the walker misses at 0
                                     // RT_SKIP 0: tick 0 runs the effect like any other frame
#ifndef FX_ON_FETCH
        cmp v_gt,x                   // the fetch test before the effect: a fetch frame runs the
        bne .fx                      //   fetch and nothing else (no effect, no pulse: GT -O1)
        lda v_dur,x
        bne .fx
        jmp fetch
#endif                               // FX_ON_FETCH: GT's own order -- the effect first, then
.fx:                                 //   the fetch test at `pulse` (GoatTracker's player.s mt_wavedone / mt_done)
#ifdef FX_ANY
        ldy v_fx,x
#if defined(FX_ON_FETCH) && RT_SKIP
        beq pulse.have               // no effect running: A is still .wavedone's speed_counter, so
                                     //   pulse's reload is skipped (-4 c). RT_SKIP 0 is excluded: a fetch
                                     //   that enters by `jmp chan.fx` holds a stream byte in A.
#else
        beq pulse                    // no effect running (the fetch test is already done)
#endif
        lda fxtbl,y
        sta .fxj+1
        ldy v_param,x
.fxj:   jmp fx_none
#else
        jmp pulse                    // no effect exists in this song
#endif
#ifdef MULSPEED
.msx:                                // MULSPEED: a pass. The Vibrato curve is a lane and steps at its
#ifdef MS_VIB                        //   voice's rate (MS_VIB); the slot's other effects -- the Vibrato,
#ifdef MS_LANES                      //   the slides, the glides, the bend lines -- step once a frame
        lda v_rv,x                   // MS_LANES: the Vibrato curve in its own class
        and ms_now
        beq .msp
#endif
        lda v_fx,x
        cmp #5
        bne .msp
        ldy v_param,x
        jmp fx_5                     // (its tail goes to pulse, which finds no fetch at $ff)
.msp:
#endif
#ifdef MS_LANES
.msxp:  lda v_rp,x                   // MS_LANES: the pulse program in its own class. Every way a pass
        and ms_now                   //   reaches the pulse comes here: .wavedone's, a frequency row's
        bne .msxg                    //   chan_done, pulse's own tests, the Vibrato curve's tail
        jmp loadregs
.msxg:
#endif
        jmp pulse.pgo
#endif
#if defined(PULSE_SKIP_SEQ) && !defined(FX_ON_FETCH)
.t0:    lda v_pattptr,x              // PULSE_SKIP_SEQ under low rastertime (the order without FX_ON_FETCH): no
        ora v_dur,x                  //   pulse on the tick of a clip's last row -- pulse.t0's test, reached from
        beq .t0s                     //   .wavedone and from chan_done (a frequency row's tick 0), in the gap after
        jmp pulse.pgo                //   the dispatch's jmp, where nothing falls through
.t0s:   jmp loadregs
#endif
.wavefreq:
        bpl .abs
#ifdef ARP_TAB
        and #$7f                     // driver 11 splits the relative case at col1 == 0: a nonzero
        bne .rel                     //   offset adds to the played note ($1548 `ADC $17a7,X`, with
        lda v_arpoff,x               //   no arpeggio in it), and 0 takes the voice's base frequency
        clc                          //   ($155a `LDA $17c8,X`), which is what the arpeggio writes.
        adc v_note,x                 //   Our note column spells that 0 as $80, relative-plus-zero.
        and #$7f                     // Round .abs, not through the WAVE_ACC store below: $155a
        jmp .abs                     //   touches no note at all, and accumulating the arpeggio's
.rel:                                //   offset into v_note would ramp the voice away by that
#endif                               //   offset every frame -- a slide where the arpeggio
        adc v_note,x                 //   holds a note
        and #$7f
#ifdef WAVE_ACC
#ifdef WAVE_ACC_ROW
        cpy #ACC_ROW+1               // WAVE_ACC_ROW: a row before the accumulating programs is an
        bcc .abs                     //   offset from the note; Y is the row + 1 (.nochange's iny)
#endif
        sta v_note,x                 // WAVE_ACC: the relative row accumulates into v_note,
                                     // after the mask, so v_note stays 0..127: freq_lo/hi are
                                     // 128 entries and fx_3 indexes them with v_note.
#ifdef FX_VIB
        tay                          // the note moved, so a running Vibrato (fx 4) recomputes its
        lda v_fx,x                   //   step through fx_7 on its next effect frame (+15 c a row):
        cmp #4                       //   a following depth is the note's semitone
        bne .wav7
        lda #7
        sta v_fx,x
.wav7:  tya
#endif
#endif
.abs:   tay
wavenote:
#if !defined(VIB_OFFSET) && !defined(VIB_SF2)
        lda #0
        sta v_vibtime,x              // a frequency-setting row resets the vibrato phase (GT 1066);
#endif                               //   VIB_SF2: driver 11 never resets it
        lda freq_lo,y
        sta v_freqlo,x
        lda freq_hi,y
storefreqhi:
        sta v_freqhi,x
#ifdef VIB_OFFSET
        jmp chan.wavedone            // VIB_OFFSET: the effect runs on a frequency-setting row too
#endif
chan_done:
#ifndef FX_ON_FETCH
        lda speed_counter            // the gatetimer frame of the event's last tick -> fetch
#ifdef MS_LANES
        bmi chan.msxp                // MS_LANES: a pass's frequency row hands on to the pass's pulse gate
#endif
#if defined(PULSE_SKIP_SEQ) && RT_SKIP
        beq chan.t0                  // PULSE_SKIP_SEQ: a frequency row's tick 0 takes the sequencer test too
#endif
        cmp v_gt,x
        bne pulse
        lda v_dur,x
#if defined(VIB_OFFSET) || defined(CMD_BENDL) || defined(CMD_ESC) || defined(PULSE_SKIP_TICK)
        bne pulse                    // VIB_OFFSET: `beq fetch` sits at +126 here and the inline pulse
        jmp fetch                    //   writes below push it out of reach; dead under RT_SKIP 0
#else                                //   anyway (storefreqhi re-enters chan.wavedone). CMD_BENDL's
        beq fetch                    //   gate in loadregs does the same, and so do CMD_ESC's fetch_cesc and
#endif                               //   PULSE_SKIP_TICK's test at pulse
#endif                               // FX_ON_FETCH: the one test below, on every path into pulse
pulse:
#ifdef FX_ON_FETCH
        lda speed_counter            // FX_ON_FETCH: GT's -O1 order in full. The effect has
#ifdef MS_LANES
        bmi chan.msxp                // MS_LANES: a pass's frequency row or Vibrato curve -> its pulse gate
#endif
#ifdef PULSE_SKIP_SEQ
        beq .t0                      // PULSE_SKIP_SEQ: a frequency row's tick 0 arrives here
#endif
.have:  cmp v_gt,x                   //   run; on the gatetimer frame of every tick the pulse is
        bne .pgo                     //   skipped (GoatTracker's player.s mt_done reads the next row
        lda v_dur,x                  //   every tick), and the event's last tick fetches
#ifdef FETCH_TEST
        bne .nofetch                 // FETCH_TEST: the fetch falls through to its jmp --
.pfetch: jmp fetch                   //   -1 c a fetch, +1 c on a gatetimer frame that does not fetch
.nofetch:
#else
        beq .pfetch
#endif
#ifdef PULSE_ON_FETCH
        jmp .pgo                     // PULSE_ON_FETCH (GT with pulse optimization off): the pulse steps on
#else                                //   every gatetimer frame too
        jmp loadregs
#endif
#ifndef FETCH_TEST
.pfetch: jmp fetch
#endif
#ifdef PULSE_SKIP_SEQ
.t0:    lda v_pattptr,x              // PULSE_SKIP_SEQ: GT -O1's `ora mt_chnpattptr,x` on tick 0
        ora v_dur,x                  //   (altplayer3.s mt_pulseexec) -- no pulse on the tick of a clip's last
        bne .pgo                     //   row, where GT's sequencer runs: v_pattptr 0 = the clip's last event
        jmp loadregs                 //   (the fetch peeked its end), v_dur 0 = that event's last tick
#endif
#elif defined(PULSE_SKIP_TICK)
        lda speed_counter            // PULSE_SKIP_TICK: GT's -O1 pulse skip alone -- no pulse
#ifdef MS_LANES
        bmi chan.msxp                // MS_LANES: a pass on its way to the pulse -> its pulse gate
#endif
        cmp v_gt,x                   //   on the gatetimer frame of any tick (the fetch-first order
        beq loadregs                 //   above already took the event's fetch); +7 c per voice-frame
#endif
.pgo:   ldy v_pulseptr,x             // tick 0 enters here directly (chan.wavedone)
        beq loadregs
        lda v_plleft,x
        bne .mid
        lda ptab-1,y
        bmi .set
        sta v_plleft,x               // new ramp row: n frames
.mid:   lda ptab,y                   // d lo/hi, 16-bit add into the 12-bit width
        clc
        adc v_pulselo,x
        sta v_pulselo,x
        sta SID+2,x                  // each half goes out as it is made (the carry survives sta),
        lda ptab+1,y                 //   lo before hi, as the Set row below writes them
        adc v_pulsehi,x
        and #$0f
        sta v_pulsehi,x
        sta SID+3,x
        dec v_plleft,x
        bne loadregs
        iny
        iny
        iny
        bne .advance                 // always
.set:   and #$0f
        sta v_pulsehi,x
        lda ptab,y
        sta v_pulselo,x
        sta SID+2,x
        lda v_pulsehi,x              // the reload keeps lo before hi
        sta SID+3,x
        iny
        iny
.advance:
        lda ptab-1,y                 // look-ahead on the next row
        cmp #$7f
        beq .jump
        cmp #$ff
        bne .store
        ldy #0                       // stop: the width persists, nothing is written any more
        beq .store
.jump:  lda ptab,y
        tay
.store: tya
        sta v_pulseptr,x
loadregs:
#ifdef GATE_FIRST
        lda v_wave,x                 // GATE_FIRST: altplayer's register load writes the control byte
        and v_gate,x                 //   before the frequency (altplayer3.s:1370-1415), which is also
        sta SID+4,x                  //   what places a window's gate-off after its HR_SR
#endif
#ifdef CMD_BENDL
        ldy v_blmode,x               // Layered pitch: a voice with a bend offset writes through bendl
        beq .nobl                    //   (7 c a call on a voice without one)
        jmp bendl
.nobl:
#endif
#ifdef VIB_OFFSET
        clc                          // VIB_OFFSET: the deflection is added at the write (+10 c)
        lda v_freqlo,x
        adc v_viblo,x
        sta SID+0,x
        lda v_freqhi,x
        adc v_vibhi,x
        sta SID+1,x
#else
        lda v_freqlo,x
        sta SID+0,x
        lda v_freqhi,x
        sta SID+1,x
#endif
#ifndef GATE_FIRST
loadregswaveonly:
        lda v_wave,x
        and v_gate,x
        sta SID+4,x
#endif
        rts

#ifdef FLAG_FOLD
fetch_noinsf:                        // FLAG_FOLD: the tie / glide copy of fetch's .noins .. .term,
        cmp #$80                     //   out of line before fetch, so the plain note path does not test
        bcc fetch_termf              //   v_newflags (-6 c a note fetch)
#ifdef TIE
        cmp #$90
        bcc fetch_dur8f
        pha
        lda v_newflags,x
        ora #$80
        sta v_newflags,x
        pla
#endif
fetch_dur8f:
        and #$0f
        sta v_newdur,x
        iny
        lda (ZP),y
fetch_termf:
        cmp #$7e
        bcc fetch_notef
        jmp fetch.store
fetch_notef:
#ifdef TRANSPOSE
        clc
        adc v_trans,x
#endif
        sta v_newnote,x
        jmp fetch.fin                // tie / glide: no gate-off, no hard restart
#endif
#ifdef FETCH_LADDER
fetch_n90:                           // FETCH_LADDER, out of line before fetch so .noins's bcs
#ifdef PFX3                          //   reaches it (nearest to fetch of the out-of-line blocks): A >= $90
        cmp #$a0                     //   after a prefix -- a stage-3 prefix ($b1+, after an instrument) or a
        bcc fetch_tie                //   tie duration ($9x)
        jmp fetch.bpfx
fetch_tie:
#endif
#ifdef TIE
        pha
        lda v_newflags,x
        ora #$80
        sta v_newflags,x
        pla
#endif
#ifdef FLAG_FOLD
        jmp fetch_dur8f
#else
        jmp fetch.dur8
#endif
#endif
#if defined(CMDS) && defined(CMD_ESC)
fetch_cesc:                          // CMD_ESC, out of line before fetch so the stage's beq reaches it
        iny                          // $bf nn : command row nn (65-255; the packer escapes rows past
        lda (ZP),y                   //   the 64 the stream byte names) -- 25 c against the direct
        sta v_newcmd,x               //   prefix's 16, so +11 c on the fetch that carries one
        iny
        lda (ZP),y
        jmp fetch.c2
#ifdef CMD2
fetch_cesc2:                         // the escaped second prefix
        iny
        lda (ZP),y
        sta v_newcmd2,x
        iny
        lda (ZP),y
        jmp fetch.nocmd
#endif
#endif
// ---- fetch: decode the next event g frames before its tick, hard restart right here ---------
fetch:
#ifdef GOFF_LATE
        lda v_goff,x                 // GOFF_LATE: the second time by, for a note read last frame (7 c a fetch)
        beq .read
        jmp goff_now
.read:
#endif
        lda v_seqlo,x
        sta ZP
        lda v_seqhi,x
        sta ZP+1
        ldy v_pattptr,x
        lda (ZP),y
        bpl .term                    // a bare terminator (note / gate-off / hold): the common event
        // prefixes come in a fixed order from the packer: [command] [command] [instrument | $b0 nn] [$b1|$b2 nn|$b3 nn|$b4|$b5 nn] [duration] terminator
#ifdef CMDS
#ifdef CMD_ESC
        cmp #$bf                     // CMD_ESC: `$bf nn` = command row nn,
        bcc .nocmd                   //   65-255, for a song over the 64 direct rows; +2 c (the beq) on
        beq fetch_cesc                    //   every direct command prefix, +11 c on an escaped one (fetch_cesc)
#else
        cmp #$c0
        bcc .nocmd
#endif
        and #$3f                     // stage 1: command row 1-64 -- the carry is set here (the
        adc #0                       //   `bcc .nocmd` fell through), so +1 costs one adc, 2 c
        sta v_newcmd,x
        iny
        lda (ZP),y
.c2:
#ifdef CMD2
#ifdef CMD_ESC
        cmp #$bf                     // the same escape on the CMD2 prefix
        bcc .nocmd
        beq fetch_cesc2
#else
        cmp #$c0                     // CMD2: a second command prefix chains, +5 c
        bcc .nocmd                   //   on a command-bearing fetch, no MULTI row
#endif
        and #$3f
        adc #0                       // the same +1 (carry set by the cmp above)
        sta v_newcmd2,x
        iny
        lda (ZP),y
#endif
#endif
.nocmd: cmp #$a0
        bcc .noins
#ifdef BPFX
        cmp #$b0
#ifdef NST
        bcs .pfx3t                   // (NST's tests put .bpfx out of this branch's reach)
#elif defined(GOFF_LATE) || defined(LEGATO_STOP)
        bcc .ins                     // (and so do theirs)
        jmp .bpfx
#else
        bcs .bpfx
#endif
#endif
.ins:   and #$0f                     // stage 2: instrument 0-15
        sta v_instr,x
#ifdef INS_ROUTE
        lda #1                       // INS_ROUTE: the event selects an instrument (+7 c on that fetch)
        sta v_newins,x
#endif
.ins2:  iny
        lda (ZP),y
.pfx3t:
#if defined(PFX3) && !defined(FETCH_LADDER)
#ifdef NST
        cmp #$b0                     // (NST: .nocmd comes by here too; a $b0 never follows an instrument)
#else
        cmp #$b1
#endif
#if defined(GOFF_LATE) || defined(LEGATO_STOP)
        bcc .noins                   // (out of reach here as well)
        jmp .bpfx
#else
        bcs .bpfx                    // stage 3: glide / accent prefix after the instrument
#endif
#endif
.noins:
#ifdef FETCH_LADDER
        cmp #$90                     // FETCH_LADDER: the plain duration first -- $80-$8f in two
        bcs fetch_n90                //   compares and a fall-through where the order below spends five; a tie or
        cmp #$80                     //   a stage-3 prefix ($9x / $b1+) goes out of line, before fetch
        bcc .term
#else
        cmp #$80
        bcc .term
#ifdef TIE
        cmp #$90                     // stage 4: sticky duration n+1; $9x also ties this note
        bcc .dur8
        pha
        lda v_newflags,x
        ora #$80
        sta v_newflags,x
        pla
#ifdef FLAG_FOLD
        jmp fetch_dur8f              // FLAG_FOLD: a tie takes the flagged copy of the note path
#endif
#endif
#endif
.dur8:  and #$0f
        sta v_newdur,x
        iny
        lda (ZP),y
.term:  cmp #$7e
        bcs .store                   // $7e hold / $7f gate-off (never $00: the peek below eats it)
#ifdef TRANSPOSE
        clc                          // a note ($01-$7d)
        adc v_trans,x
#endif
        sta v_newnote,x
#if (defined(TIE) || defined(GLIDE) || defined(GLIDE_FUSED)) && !defined(FLAG_FOLD)
        lda v_newflags,x
        bne .fin                     // tie / glide: no gate-off, no hard restart
#endif
#ifdef NST_ON
        jsr nst_cls                  // NST_ON: the record's own two answers, and the voice's switches over them
        bmi .none                    // no gate-off, so no hard restart
        asl
        bmi .gate                    // the gate-off alone
#else
#ifdef NST_R
        lda v_nst,x                  // NST_R: Re-attack switched off, as for a legato record below
        and #NST_R
        bne .none
#endif
#if (defined(HR) && defined(NOHR)) || defined(LEGATO_INS)
        lda v_instr,x
#endif
#ifdef LEGATO_INS
.flg:   cmp #FIRSTLEGATO             // LEGATO_INS: GT's instrument legato (gatetimer $40) -- its records
        bcs .none                    //   sort last: no gate-off and no hard restart (GT 1400-1403)
#endif
#if defined(HR) && defined(NOHR)
.fnh:   cmp #FIRSTNOHR               // the first no-HR record: pack3 sorts the hard-restart records first
        bcs .gate                    // no-HR instrument: gate off, but no ADSR pair (GT 1303-1339)
#endif
#ifdef NST_H
        lda v_nst,x                  // NST_H: the hard restart switched off, as for a no-HR record
        and #NST_H
        bne .gate
#endif
#endif
#ifdef GOFF_LATE
#ifdef HR
        lda #$81                     // GOFF_LATE: what is due now, or is it the next frame's? A hard restart,
        jsr goff_wait
        jmp .hr
#endif
.gate:  lda #$01                     //   or a gate-off alone
        jsr goff_wait
        jmp .nohr
.hr:
#endif
#ifdef HR
#ifdef GATE_FIRST
.hrad:  lda #HR_AD                   // GATE_FIRST: altplayer's pair is AD, then SR (altplayer3.s:1328-1340)
        sta SID+5,x
.hrsr:  lda #HR_SR
        sta SID+6,x
#else
.hrsr:  lda #HR_SR                   // hard restart: two immediate stores + the gate mask (GT 1311-1327)
        sta SID+6,x                  //   (the song's HR_SR / HR_AD; nothing writes these operands)
.hrad:  lda #HR_AD
        sta SID+5,x
#endif
#if defined(HR_PULSE_HOLD) && !defined(NOHR_PULSE_HOLD)
#ifdef NST_PK
        lda v_pulseptr,x             // NST_PK: where a note that leaves the program running goes on. One
        beq .hkept                   //   stopped already keeps the place it has: the host runs an event's
        sta v_pulsekp,x              //   fetch again after an edit
#endif
        lda #0                       // HR_PULSE_HOLD (SidFactory2's and SID-Wizard's): the pulse program
        sta v_pulseptr,x             //   stops for the window (the width stays), the wave walks on, no
#ifdef NST_PK
.hkept:
#endif
#endif                               //   TEST -- as SF2's own window does; the init reseats
                                     //   the instrument's program at the tick (7 c per hard-restarted
                                     //   note; A carries the patched HR_AD here, hence the load)
#ifdef HR_PARK
        jmp .park                    // PARK style, out of line below: inline it is 19 bytes
#endif                               //   inside `bcs .bpfx`'s span, which is 2 bytes over
#ifndef HR_KEEP_FX
        lda #0
        sta v_fx,x                   // HR_QUIET_FX: the outgoing effect stops for the window
#endif                               // HR_KEEP_FX: GT runs it through the window
#endif
#ifndef GOFF_LATE
.gate:
#endif
.nohr:
#ifdef NOHR_PULSE_HOLD
#ifdef ARP_WALK
        jsr hold_walk                // ARP_WALK: the hold, or the arpeggio's walk -- out of line, since
#else                                //   12 bytes inline would put BPFX's `bcs .bpfx` out of reach
#ifdef NST_PK
        lda v_pulseptr,x             // (NST_PK: as at HR_PULSE_HOLD's)
        beq .nkept
        sta v_pulsekp,x
#endif
        lda #0                       // NOHR_PULSE_HOLD: the hold on every note's
        sta v_pulseptr,x             //   window, a no-HR instrument's too -- driver 11's two window
#ifdef NST_PK
.nkept:
#endif
#endif
#endif                               //   frames go $1183 -> $1527, past its pulse block, whatever the
                                     //   HR flag. The HR path
                                     //   falls in here, so its own store is compiled out; PARK zeroes
                                     //   the cursor at .park
        lda #$fe                     // RUN style: gate masked, programs keep walking
        sta v_gate,x
#ifdef LEGATO_STOP
        bne .fin                     // always
.none:
#if defined(HR_PULSE_HOLD) || defined(NOHR_PULSE_HOLD)
        jsr goff_hold
#endif
        lda #0
        sta v_fx,x
#else
.none:
#endif
.fin:   iny                          // peek (GT 1342-1348): $00 next = sequence spent -> resolve at tick 0
        lda (ZP),y
        beq .keep
        tya
.keep:  sta v_pattptr,x
#ifdef GOFF_LATE
.tail:
#endif
#if RT_SKIP || defined(FX_ON_FETCH)
#ifdef PULSE_ON_FETCH
        jmp pulse.pgo                // PULSE_ON_FETCH: the pulse walks on the fetch frame -- SF2 steps its
#else                                //   program every frame (a hard-restart fetch has zeroed the cursor under
#if defined(FETCH_LOADREGS) && !defined(CMD_BENDL)   //   HR_PULSE_HOLD, so the window still holds), and so does GT with pulse
#ifdef GATE_FIRST                    //   optimization off. GT -O1: no effect and no pulse here
        lda v_wave,x                 // FETCH_LOADREGS: loadregs copied in, as GT's
        and v_gate,x                 //   mt_getnewnote falls into mt_loadregs -- the jmp is 3 c a fetch
        sta SID+4,x
#endif
#ifdef VIB_OFFSET
        clc
        lda v_freqlo,x
        adc v_viblo,x
        sta SID+0,x
        lda v_freqhi,x
        adc v_vibhi,x
        sta SID+1,x
#else
        lda v_freqlo,x
        sta SID+0,x
        lda v_freqhi,x
        sta SID+1,x
#endif
#ifndef GATE_FIRST
        lda v_wave,x
        and v_gate,x
        sta SID+4,x
#endif
        rts
#else
        jmp loadregs                 // (CMD_BENDL: the copy above would write no bend offset)
#endif
#endif
#else                                // RT_SKIP 0 without FX_ON_FETCH: the effect and the pulse run on the
        jmp chan.fx                  //   fetch frame too. Not under FX_ON_FETCH: the effect runs before this fetch,
#endif                               //   and chan.fx's tail would reach pulse's fetch test again with v_dur not
                                     //   yet reloaded -- a fetch per pass until the call runs away
.store: cmp #$7f
        bne .hold
        lda #$fe                     // $7f gate-off, GoatTracker's rule: the gate mask lands on the fetch frame
#if defined(GATE_TICK) || defined(GATE_ON_TICK)
        sta v_newgate,x              //   SidFactory2's and SID-Wizard's: parked for the tick frame (chan_tick applies it)
#else
        sta v_gate,x
#endif
        lda #0
.hold:  sta v_newnote,x              // 0 = gate-off, $7e = hold (a command may ride on either)
#if defined(FX_ON_HOLD) && RT_SKIP
        lda speed_counter            // FX_ON_HOLD: a hold-event fetch runs the effect on
        beq .fin                     //   its frame, GT's order (a fetch on tick 0 -- a one-frame
        iny                          //   gatetimer -- keeps -R1's rule: no effect there). The peek
        lda (ZP),y                   //   is .fin's; the effect's tails reach `pulse`, where the
        beq .hkeep                   //   PULSE_SKIP_TICK test lands on loadregs: no pulse on the
        tya                          //   gatetimer frame.  v_dur := -1 marks the event spent: a
.hkeep: sta v_pattptr,x              //   toneporta's arrival re-enters wavenote -> chan_done, whose
        lda #$ff                     //   fetch test would otherwise fetch again and run the effect
        sta v_dur,x                  //   twice in the frame;
        jmp chan.fx                  //   the tick's dec;bmi reloads it either way.  13 c + the
#else                                //   effect on a hold fetch; a note fetch unchanged
        jmp .fin
#endif
#ifdef BPFX
.bpfx:
#ifdef NST
#if defined(GLIDE) || defined(GLIDE_FUSED) || defined(ACCENT) || defined(KEYON) || defined(NDL) || defined(INSTR_ESC)
        cmp #$b8
        bcc .bnst                    // NST: $b8-$be (+5 c on every other $bx prefix)
#endif
#ifdef NST_LONG
        iny                          // $be nn: the row is the next byte, past six different ones
        lda (ZP),y
#endif
#ifdef NST_TAB
        sty tmp                      // the switches a row leaves alone are the voice's still
        tay
        lda v_nst,x
#ifdef NST_LONG
        and nst_and,y
        ora nst_or,y
#else
        and nst_and-$b8,y
        ora nst_or-$b8,y
#endif
        ldy tmp
#endif
        sta v_nst,x
        iny
        lda (ZP),y
        jmp .pfx3t                   // a glide, accent or key-on may follow it
.bnst:
#endif
#ifdef NDL
        cmp #$b7
        beq .bndl                    // NDL: $b7 nn, a late note (+4 c on a $bx prefix)
#endif
#ifdef INSTR_ESC
        cmp #$b1
        bcc .b0
#endif
#ifdef ACCENT
        cmp #$b3
        beq .b3
#endif
#if defined(KEYON) || defined(GLIDE_FUSED)
#ifdef ACCENT
        bcs .bhi                     // $b4 / $b5 (+2 c on a glide prefix, under the axes only)
#else
        cmp #$b4
        bcs .bhi
#endif
#endif
#ifdef GLIDE
        cmp #$b2
        bne .b1
        iny                          // $b2 nn : glide, rate = speed index nn
        lda (ZP),y
.glid:  sta v_newglide,x
        lda v_newflags,x
        ora #$10
        sta v_newflags,x
        iny
        lda (ZP),y
#ifdef FLAG_FOLD
        jmp fetch_noinsf
#else
        jmp .noins
#endif
.b1:    lda #0                       // $b1 : glide at the instrument's default rate -- rate 0 in
        beq .glid                    //   v_newglide; the tick-0 code path reads ins_glide (GLIDE_DEFAULT)
#endif
#ifdef ACCENT
.b3:    iny                          // $b3 nn : sustain accent
        lda (ZP),y
        sta v_newacc,x
        iny
        lda (ZP),y
        jmp .noins
#endif
#ifdef INSTR_ESC
.b0:    iny                          // $b0 nn : instrument nn
        lda (ZP),y
#ifdef INS_HELD
        and #$7f                     // INS_HELD: with bit 7 set, the instrument the note has already -- not a
        sta v_instr,x                //   select (+9 c on an escaped select)
        cmp (ZP),y
        bne .b0in
#else
        sta v_instr,x
#endif
#ifdef INS_ROUTE
        lda #1
        sta v_newins,x
#endif
.b0in:  jmp .ins2
#endif
#if defined(KEYON) || defined(GLIDE_FUSED)
.bhi:
#ifdef GLIDE_FUSED
        cmp #$b5
        bne .b6
        iny                          // $b5 nn : fused glide, nn = the packer's fused curve cursor;
        lda (ZP),y                   //   the tick-0 code path enters fx 5 at it
        sta v_newglide,x
        lda v_newflags,x
        ora #$30                     //   glide, and fused
        sta v_newflags,x
        iny
        lda (ZP),y
#ifdef FLAG_FOLD
        jmp fetch_noinsf
#else
        jmp .noins
#endif
.b6:
#ifdef GLIDE_FUSED2
        cmp #$b6
        bne .b4
        iny                          // $b6 nn : fused glide on the second vibrato page (vtab+256):
        lda (ZP),y                   //   the tick-0 code path enters fx 7 at nn (the pool's second page)
        sta v_newglide,x
        lda v_newflags,x
        ora #$70                     //   glide, fused, page 2
        sta v_newflags,x
        iny
        lda (ZP),y
#ifdef FLAG_FOLD
        jmp fetch_noinsf
#else
        jmp .noins
#endif
#endif
#endif
.b4:
#ifdef KEYON
        lda #$ff                     // $b4 : key-on on a hold -- the gate rises on the fetch frame,
#if defined(GATE_TICK) || defined(GATE_ON_TICK)
        sta v_newgate,x              //   SidFactory2's and SID-Wizard's: on the tick frame instead, as $7e's $138f
#else
        sta v_gate,x                 //   where GT2 sets gate = $ff at its gatetimer (gplay.c:923),
#endif
        iny                          //   the frame the mask falls on for a gate-off (8 c)
        lda (ZP),y
        jmp .noins
#else
        jmp .noins                   // a $b4 without the axis: nothing to decode (never emitted)
#endif
#endif
#ifdef NDL
.bndl:  lda v_ndl,x                  // NDL: the event seen before -- this is its late fetch, which steps over
        bne .ndls                    //   the prefix
        iny                          // the event's first sighting: it waits nn frames, its fetch with it, and
        lda (ZP),y                   //   v_pattptr stays on the event, so the late fetch decodes it whole
        sta v_ndl,x
        lda v_gt,x                   // the gatetimer it was due by
        sta v_ndlg,x
        sec
        sbc v_ndl,x                  // g - N: before its tick, the late fetch's frame. N >= g leaves it to the
        beq .ndlw                    //   tick: on the tick frame, or after it (chan_tick.ndefer)
        bcc .ndlw
        sta v_gt,x
.ndlw:  jmp loadregs                 // a frame that fetched nothing: no effect and no pulse, as a fetch's
.ndls:  ora #$80                     // fetched
        sta v_ndl,x
        iny                          // step over $b7 nn
        iny
        lda (ZP),y
        jmp .pfx3t                   // a glide, accent or key-on may follow it
#endif
#endif
#if defined(HR) && defined(HR_PARK)
.park:  lda #$08                     // PARK style: test bit, gate off, programs stopped
        sta v_wave,x
        lda #0
        sta v_waveptr,x
#ifndef NST_P
        sta v_pulseptr,x
#endif
        sta v_fx,x                   // HR_QUIET_FX: the outgoing effect stops for the window
#ifdef NST_P
        lda v_nst,x                  // NST_P: the pulse program walks on where the voice's notes leave it running
        and #NST_P
        bne .pkd
        sta v_pulseptr,x
.pkd:
#endif
#ifdef GOFF_LATE
        lda v_goff,x                 // GOFF_LATE: the second time by has nothing to read
        beq .pkf
        jmp goff_now.done
.pkf:
#endif
        jmp .fin
#endif

#if (defined(GOFF_LATE) || defined(LEGATO_STOP)) && (defined(HR_PULSE_HOLD) || defined(NOHR_PULSE_HOLD))
// ---- the window's pulse hold, for the two that stop the voice's programs out of line. X and Y kept
goff_hold:
#ifdef ARP_WALK
        jmp hold_walk
#else
#ifdef NST_PK
        lda v_pulseptr,x             // (NST_PK: as at HR_PULSE_HOLD's)
        beq .held
        sta v_pulsekp,x
#endif
        lda #0
        sta v_pulseptr,x
.held:  rts
#endif
#endif

#ifdef GOFF_LATE
// ---- GOFF_LATE: a struck note just read, A what it gets ahead of it, $81 a hard restart or $01 a gate-off.
// Returns where that is to be done now. Where its record's gatetimer is 1 it does not: the voice's pulse and
// effect stop here, as they do for any note, and the fetch test is aimed at the next frame for the rest
// (goff_now). X and Y kept
goff_wait:
        sta v_goff,x
#ifdef NDL
        lda v_ndl,x                  // (a late note's fetch has frames of its own)
        bne .now
#endif
        sty tmp
        ldy v_instr,x
        lda ins_gt,y
        ldy tmp
        and #$3f
        cmp #1
        bne .now
        sta v_gt,x                   // A = 1
        pla                          // not back to the caller
        pla
#if defined(HR_PULSE_HOLD) || defined(NOHR_PULSE_HOLD)
        jsr goff_hold
#endif
#if !defined(HR_PARK) && !defined(HR_KEEP_FX)
        lda v_goff,x
        cmp #1
        beq .fx                      // (one with no hard restart keeps its effect, whatever its gatetimer)
        lda #0
        sta v_fx,x
.fx:
#endif
        jmp fetch.fin
.now:   lda #0
        sta v_goff,x
        rts

// the second time by, on the frame ahead of the note: what v_goff says is left
goff_now:
#ifdef HR
        bpl .gate
#ifdef GATE_FIRST
        lda #HR_AD
        sta SID+5,x
        lda #HR_SR
        sta SID+6,x
#else
        lda #HR_SR
        sta SID+6,x
        lda #HR_AD
        sta SID+5,x
#endif
#ifdef HR_PARK
        jmp fetch.park               // (back at .done, by the byte)
#endif
.gate:
#endif
        lda #$fe
        sta v_gate,x
.done:  lda #0
        sta v_goff,x                 // (the fetch test is aimed back by the note's init)
        jmp fetch.tail
#endif

#ifdef ARP_WALK
// ---- the window's pulse hold under ARP_WALK: the outgoing record (v_snd)
// flagged INSTR_ARP_WALK (ins_gt bit 6, an SF2 T3 arpeggio) walks its pulse through the window --
// driver 11's one exception to the hold, $1183 -> $139c on effect type 4 -- and every other holds.
// Y is the fetch's stream index. Placed here, past the fetch's last local label, so the global
// label ends no scope anything still refers to.
hold_walk:
        sty tmp
        ldy v_snd,x
        lda ins_gt,y
        ldy tmp
        and #$40
        bne .walk
#ifdef NST_PK
        lda v_pulseptr,x             // (NST_PK: as at HR_PULSE_HOLD's)
        beq .walk
        sta v_pulsekp,x
        lda #0
#endif
        sta v_pulseptr,x             // A = 0: the hold
.walk:  rts
#endif

#ifdef NST_ON
// ---- NST_ON: what the note in hand gets ahead of it: bit 7 no gate-off (and so no hard restart), bit 6
// no hard restart. ins_cls has the record's own two there; v_nst a switch that is off in the same two, one
// that is on in the two below them. X and Y kept; the flags are A's
nst_cls:
        sty tmp
        ldy v_instr,x
        lda v_nst,x
        asl
        asl
        eor #$ff
        and ins_cls,y
        ldy tmp
        ora v_nst,x
        rts
#endif

// ---- orderlist: select this voice's next sequence (the first fetch of it follows at its gatetimer frame)
#ifdef SEQ_SPREAD
// SEQ_SPREAD: an orderlist step due on a tick. Voice 3's (and voice 2's under
// SEQ_SPREAD2) waits for the tick's first plain frame, the quiet one before the fetch that reads the
// new clip (the packer's rule: tick length >= gatetimer + 3). play's frame-class branch is aimed at
// .sp2 for that one frame, so no other frame pays a test for it; the reload frame between is left alone.
seqspread:
#ifdef SEQ_SPREAD2
        cpx #7
        bcc seqnext
        bne .p2
        stx seq_p1
        bcs .arm                     // C still set by the cpx
.p2:
#else
        cpx #14
        bne seqnext
#endif
        stx seq_p2
.arm:   lda #(play.sp2 - (play.bplop + 2)) & 255
        sta play.bplop+1
        rts
#endif
seqnext:
        lda v_ollo,x
        sta ZP
        lda v_olhi,x
        sta ZP+1
        ldy v_olpos,x
.ol:    lda (ZP),y
        iny
        cmp #$fe                     // $00-$fd : a sequence, 254 of them,
        bcc .seq                     //   +2 c per orderlist byte against the 128-sequence bpl
#ifdef TRANSPOSE
        beq .trans
#endif
        lda (ZP),y                   // $ff nn : loop to entry nn
        tay
        jmp .ol
#ifdef TRANSPOSE
.trans: lda (ZP),y                   // $fe nn : transpose (sticky)
        iny
        sta v_trans,x
        jmp .ol
#endif
.seq:   pha
        tya
        sta v_olpos,x
        pla
        tay
        lda seq_lo,y
        sta v_seqlo,x
        lda seq_hi,y
        sta v_seqhi,x
        lda #0
        sta v_pattptr,x
        rts

// ---- channel routine, tick-0 frame (GT mt_tick0 .. mt_newnoteinit) ---------------------------
chan_tick:
        dec v_dur,x
        bmi .event
#ifdef SEQ_LATE
        bne .cont                    // SEQ_LATE: the orderlist moves on the last tick of a
        lda v_pattptr,x              //   clip's last event, where GT's sequencer runs (mt_checknewpatt on
        bne .cont                    //   the last row's tick 0), not on the event's first tick, which
#ifdef SEQ_SPREAD
        jsr seqspread
#else
        jsr seqnext                  //   also starts its note -- the same registers on a quieter frame
#endif
.cont:
#endif
        jmp chan                     // continuing: a plain frame (effects skipped by the tick-0 test)
#ifdef NDL
.ndefer: ora #$40                    // NDL: a late note's tick -- its event waits; past the tick, and its
        sta v_ndl,x                  //   count starts on the reload
        lda #0
        sta v_dur,x                  // held at 0 until the event runs, so the re-aimed gatetimer finds fetch
        lda #$20
        sta play.nrl                 // the reload's hook a `jsr ndl_reload`
        lda v_ndl,x
        bmi .ndw                     // fetched before its tick: the init comes N frames after it
        and #$1f
        cmp v_ndlg,x
        bcc .ndf                     // N < g and not yet fetched: its frame has passed (a voice's first event)
        bne .ndw                     // N > g: the fetch comes N - g frames after the tick
.ndf:   jmp fetch                    // N <= g: the late fetch on the tick frame, its hard restart with it
.ndw:   jmp chan                     // the event waits; the voice plays on
#endif
.event:
#ifdef NDL
        lda v_ndl,x
        bne .ndefer                  // NDL: a late note (6 c an event)
#endif
        lda v_pattptr,x
        bne .noseam
#ifdef SEQ_LATE
        lda v_newdur,x               // SEQ_LATE: a one-tick last event -- its first tick is its last
        bne .noseam
#endif
#ifdef SEQ_SPREAD
        jsr seqspread
#else
        jsr seqnext                  // the fetch peeked a $00: resolve the orderlist here (GT 766-803)
#endif
.noseam:
        lda v_newdur,x               // sticky duration (n = ticks-1)
        sta v_dur,x
        lda v_newnote,x
        beq .cmd                     // gate-off: already applied at the fetch
        cmp #$7e
        bne .note
.cmd:
#if defined(GATE_TICK) || defined(GATE_ON_TICK)
        lda v_newgate,x              // GATE_TICK: the $7f / $b4 mask the fetch parked goes pending here, on the
        beq .ngt                     //   tick frame, and lands on the frame after it (play's reload path):
#ifdef GATE_ON_TICK
        sta v_gate,x                 // GATE_ON_TICK: it lands now
#else
        sta v_gatepend,x             //   SF2's `---` / `+++` publish one frame after the row's tick
#endif
        lda #0
        sta v_newgate,x
.ngt:
#endif
#ifdef CMDS
        ldy v_newcmd,x               // hold / gate-off: the command, then a plain frame
        beq .nocmd2
.cmd2:  lda cmd_lo,y
        sta .cj2+1
#ifndef CMD_LOW
        lda cmd_hi,y
        sta .cj2+2
#endif
.cj2:   jsr cmd_page
#ifdef CMD2
        ldy v_newcmd2,x              // CMD2: the second prefix runs after the first, once (+7 c
        beq .cclr2                   //   per command tick, the chain's whole per-tick cost)
        lda #0
        sta v_newcmd2,x
        beq .cmd2                    // always: Y = the second row
.cclr2:
#endif
        lda #0
        sta v_newcmd,x
.nocmd2:
#endif
#ifdef NOTE_LATE
        lda v_newflags,x             // NOTE_LATE: a tie's or a slide's tick ends here (.tie and .chain leave the
        beq .steps                   //   flags up for it), and the voice goes on from its new note next frame
        lda #0
        sta v_newflags,x
        lda v_wave,x
        and v_gate,x
        sta SID+4,x
        rts
.steps:
#endif
        jmp chan
.note:
#ifdef INS_ROUTE
        ldy v_newins,x               // INS_ROUTE: SF2's instrument flag
        beq .nrt                     //   $20, applied where driver 11 applies it -- at the instrument
#ifdef TIE
        ldy v_newflags,x             //   select of a trigger ($1190: the pending byte $1795,X, bit 7 ->
        bmi .nrt                     //   $11b7-$11cc); a tied row ($17e6,X = 1) neither gates nor selects,
#endif                               //   the pending bit rides through it to the next trigger -- the mark
        pha                          //   the fetch set does the same here. Glides trigger and select.
        lda #0                       //   7 c on an unmarked note (A = the note, kept)
        sta v_newins,x
        ldy v_instr,x
        lda ins_gt,y                 //   the record's flag (bit 7): the voice's bit of the sticky
        bmi .rset                    //   nibble set or cleared, $d417 rebuilt as the last SETF row's
        lda vbit,x                   //   own byte | the nibble (the driver's publish, $165f; c_frout's
        eor #$ff                     //   form): 42 / 46 c on a select (set / clear).  A
        and flt_rout                 //   CMD_FROUTE at each change instead would land some
        jmp .rst                     //   changes a step late (one command a step)
.rset:  lda vbit,x
        ora flt_rout
.rst:   sta flt_rout
        ora flt_last
        sta play.fctl+1
        pla
.nrt:
#endif
#ifdef CMD_BENDL
        ldy v_blmode,x               // Layered pitch: a struck note ends the voice's bend, its offset
        beq .nobl                    //   going into the frequency first -- so a glide leaves from the
        pha                          //   bent pitch, as bend::walk_at has it, where a plain note's
        clc                          //   wave row and a tie set their own (7 c a note without one)
        lda v_freqlo,x
        adc v_bllo,x
        sta v_freqlo,x
        lda v_freqhi,x
        adc v_blhi,x
        sta v_freqhi,x
        lda #0
        sta v_blmode,x
        pla
.nobl:
#endif
#if defined(TIE) || defined(GLIDE) || defined(GLIDE_FUSED)
        ldy v_newflags,x
        beq .plain
#ifdef TIE
        bmi .tie
#endif
#if defined(GLIDE) || defined(GLIDE_FUSED)
        sta v_note,x                 // glide: the old sound slides to the new note (fx 3)
#ifdef GLIDE_FUSED
        tya
        and #$20
        beq .chain
        lda #5                       // fused: the slide is rows of the vibrato curve the
#ifdef GLIDE_FUSED2
        cpy #$40                     //   (a $40 in the flags: the curve sits on the second page, fx 7)
        bcc +
        lda #7
:
#endif
        sta v_fx,x                   //   packer made from the song's glide rule; v_note is the new note and
        lda v_newglide,x             //   the curve's first row carries the slide's start below it
        sta v_param,x
        lda #0
        sta v_vibtime,x
        sta v_newflags,x
        jmp .cmd
.chain:
#endif
#ifdef GLIDE
        lda #3
        sta v_fx,x
#if defined(FX_VIB) && !defined(VIB_SF2) && !defined(VIB_OFFSET)
        ldy v_instr,x                // GoatTracker's rule: a toneporta note still runs GoatTracker's new-note
        lda ins_vdelay,y             //   init, which reloads the instrument vibrato's delay (gplay.c:
        sta v_vibdelay,x             //   506), counted from the next 000 (c_fxreset -> fx 1)
#endif
        lda v_newglide,x
#ifdef GLIDE_DEFAULT
        bne .grate                   // $b2 nn : the rate came in the stream
        ldy v_instr,x                // $b1 : the instrument's default, a speed index (ins_glide)
        lda ins_glide,y
.grate:
#endif
        sta v_param,x
#ifndef NOTE_LATE
        lda #0
        sta v_newflags,x
#endif
        jmp .cmd
#endif
#endif
#ifdef TIE
.tie:   sta v_note,x                 // tie: jump to the new pitch, programs untouched
#ifdef TIE_GT
        lda #3                       // TIE_GT: GT's `3 00` -- fx 3 at speed 0 snaps to the
        sta v_fx,x                   //   note on the first effect frame (tick 1 under RT_SKIP) and every
        ldy v_instr,x                //   one after; the note init reloads the instrument vibrato's delay
        lda ins_vdelay,y             //   (mt_newnoteinit), and the importer's reset row hands the slot
        sta v_vibdelay,x             //   back to the instrument's own effect on the next row
        lda #0
        sta v_newflags,x
        sta v_param,x
        jmp .cmd
#endif
        tay
        lda #0
#ifndef NOTE_LATE
        sta v_newflags,x
#endif
#ifndef VIB_SF2
        sta v_vibtime,x              // (VIB_SF2 keeps the phase through a tie, as through every note move)
#endif
        lda freq_lo,y
        sta v_freqlo,x
        lda freq_hi,y
        sta v_freqhi,x
#ifdef FX_VIB
        lda v_fx,x                   // a following depth is the note's semitone, so a tie that moves
        cmp #4                       //   the pitch sends a running fx 4 back through fx_7 (+9 c a tie)
        bne .tiev
        lda #7
        sta v_fx,x
.tiev:
#endif
#if defined(CMD_BEND) || defined(CMD_BENDP)
        lda v_fx,x                   // a tie ends a bend: its target is a pitch worked out from the note
#ifdef CMD_BEND
        cmp #(fxtbl_bend - fxtbl)    //   before, and the slide would pull the new note back to it -- so
#else
        cmp #(fxtbl_bendp - fxtbl)
#endif
#ifdef CMD_BENDP
        bcc .tieb                    //   the slot goes back to the instrument's own effect (+9 c a tie): every
#else                                //   bend line's number from the first's on, the table's last entries
        bne .tieb                    //   the slot goes back to the instrument's own effect (+9 c a tie)
#endif
        jsr c_fxreset
.tieb:
#endif
        jmp .cmd
#endif
#endif
.plain: sta v_note,x                // the note init (GT 813-910): reads the instrument arrays in place
#ifdef MULSPEED
        lda vbit,x                   // MULSPEED: this voice's passes are off for the rest of the frame --
        eor #$ff                     //   its first rows are the next frame call's, as at 1x (SID-Wizard's
        and ms_live                  //   ARPSCNT test, "don't allow multispeed to destruct 1st frame
        sta ms_live                  //   waveform-setting")
#endif
#ifdef VIB_OFFSET
        lda #0
        sta v_viblo,x                // VIB_OFFSET: a plain note starts with no deflection and
        sta v_vibhi,x                //   at the top of its curve.
        sta v_vibtime,x              //   Under GoatTracker's rule the first wave row's frequency set does
#endif                               //   this reset (wavenote); this axis lifts that reset.
        ldy v_instr,x
        tya
        sta v_snd,x                  // host readback: the sounding instrument
#ifdef MS_CLASS
#ifdef MS_LANES
        lda ins_rprof,y              // MS_LANES: the record's rate profile, a class a walker ($80: the
        tay                          //   voice's own); v_rc is any walker's, the voice's test on a pass
        lda ms_pw,y
        bpl .rw
        lda ms_vc,x
.rw:    sta v_rw,x
        sta v_rc,x
        lda ms_pp,y
        bpl .rp
        lda ms_vc,x
.rp:    sta v_rp,x
        ora v_rc,x
        sta v_rc,x
        lda ms_pv,y
        bpl .rv
        lda ms_vc,x
.rv:    sta v_rv,x
        ora v_rc,x
        sta v_rc,x
#ifdef ARP_TAB
        lda ms_pa,y
        bpl .ra
        lda ms_vc,x
.ra:    sta v_ra,x
        ora v_rc,x
        sta v_rc,x
#endif
        lda ms_pf,y                  // the cutoff program's, which a seize takes: no part of the voice's test
        bpl .rf
        lda ms_vc,x
.rf:    sta v_rf,x
        ldy v_instr,x                // the record again, for the arrays below
#else
        lda ins_rc,y                 // MS_CLASS: the record's class ($80: the voice's own)
        bpl .rc
        lda ms_vc,x
.rc:    sta v_rc,x
#endif
#endif
#ifdef GOFF_LATE
        lda #0                       // GOFF_LATE: the column is the coming note's (goff_wait). Nothing is owed past
        sta v_goff,x                 //   the note, were it a key that struck ahead of the gate-off
        lda v_gdef,x
        sta v_gt,x
#else
        lda ins_gt,y                 // per-instrument g; 0 = the voice's default (no record split)
#if defined(INS_ROUTE) || defined(ARP_WALK)
        and #$3f                     // INS_ROUTE: bit 7 of the column is the routing flag (+2 c);
#endif                               //   ARP_WALK: bit 6 the arpeggio's window walk
        bne +
        lda v_gdef,x
:       sta v_gt,x
#endif
        lda ins_fx,y
        sta v_fx,x
        lda ins_vparam,y
        sta v_param,x
        lda ins_vdelay,y
        sta v_vibdelay,x
#ifdef FX_VIB
        lda ins_vdepth,y             // the Vibrato's depth byte; its rate is
        sta v_vdepth,x               //   ins_vparam above and its follows flag bit 7 of ins_vdelay
#ifdef VIB_SF2
        lda #0                       // VIB_SF2: driver 11 seeds the phase at the note ($12bd), where
        sta v_vibtime,x              //   GoatTracker's wavenote does it on the first frequency-setting row
#endif
#endif
        lda ins_fw,y
#ifdef FW_KEEP
        cmp #$fe                     // FW_KEEP: GT's firstwave $fe/$ff = gate off/on with the
        bcc .fwset                   //   waveform kept (gplay.c:512) -- the byte is the gate mask
        sta v_gate,x
        jmp .fwdone
.fwset:
#endif
        sta v_wave,x
        lda #$ff
        sta v_gate,x
.fwdone:
#ifdef GATE_FIRST
        lda v_wave,x                 // GATE_FIRST: the gate goes on here, while the window's HR_AD/HR_SR
        and v_gate,x                 //   are still in the chip, and the instrument's AD lands after the
        sta SID+4,x                  //   pointer loads below -- the loads altplayer3.s:854-893 puts between
#endif                               //   them, which is what decides whether the delay bug fires
#ifdef NST_P
        lda v_nst,x                  // NST_P: the voice's notes leave the pulse program running
        and #NST_P
#ifdef NST_PK
        beq .pnew
        lda v_pulsekp,x              // NST_PK: on from where the window stopped it, where one did
        beq .nopulse
        sta v_pulseptr,x
        lda #0
        beq .pkept                   // always
.pnew:
#else
        bne .nopulse
#endif
#endif
        lda ins_pulse,y
#ifdef NST_PK
        beq .pkept
#else
        beq .nopulse
#endif
        sta v_pulseptr,x
        lda #0
        sta v_plleft,x
#ifdef NST_PK
.pkept: sta v_pulsekp,x
#endif
.nopulse:
#ifdef FILTER
#ifndef FILTER_ANY
.own:   cpx #OWNER                   // FILTER_OWNER: only the owner voice seizes (the default);
        bne .nofilt                  //   the song's owner, as X (4 = the global lane: no voice)
#endif
#ifdef NST_C
        lda v_nst,x                  // NST_C: ...and the cutoff program
        and #NST_C
        bne .nofilt
#endif
        lda ins_filt,y
        beq .nofilt
        sta play.fstep+1             // seize the filter program
#ifdef MS_FILT
        lda vbit,x                   // MS_FILT: the program steps on the passes of the voice that seized it
        sta ms_fv
#ifdef MS_CLASS
#ifdef MS_LANES
        lda v_rf,x                   // MS_CLASS: in the class the sounding instrument steps the cutoff in
#else
        lda v_rc,x
#endif
        sta ms_fc
#endif
#endif
#ifdef FILT_PAGES
        lda ins_fpg,y                // FILT_PAGES: the program's page -- the walker's seven table reads get
        bne .fp1                     //   the page's high byte (cutoff programs past one page)
        lda #(ftab-1)>>8
        sta play.r1+2
        sta play.fnext+2
        lda #(ftab)>>8
        sta play.r2+2
        sta play.fset+2
        sta play.r5+2
        sta play.fjump+2
        lda #(ftab+1)>>8
        sta play.r3+2
#ifdef FILT_LO
        sta play.r6+2                // FILT_LO: the Set's low byte shares .r3's page
#endif
        jmp .fpd
.fp1:   lda #(ftab+255)>>8
        sta play.r1+2
        sta play.fnext+2
        lda #(ftab+256)>>8
        sta play.r2+2
        sta play.fset+2
        sta play.r5+2
        sta play.fjump+2
        lda #(ftab+257)>>8
        sta play.r3+2
#ifdef FILT_LO
        sta play.r6+2
#endif
.fpd:
#endif
        lda #0
        sta play.ftime+1
#ifdef CUT_START
        sta foff                     // CUT_START: the note's jumps where its program has them, until a cutoff
#endif                               //   command on its step moves them (c_cutstart)
.nofilt:
#endif
        lda ins_wave,y
        sta v_waveptr,x
        lda #0
        sta v_wavetime,x
#ifdef ARP_TAB
#ifdef ARP_STICKY
        lda v_arpsel,x               // ARP_STICKY: the voice's selected arpeggio wins over the record's
        bne .arpsel
#endif
        lda ins_arp,y                // driver 11 re-seeds the arpeggio at every trigger that runs
        sta v_arpptr,x               //   one ($11ec-$11f5: the cursor from the program start, the
        lda ins_arpspd,y             //   counter from the speed), so the cursor is a note's, not a
#ifdef ARP_STICKY                    //   voice's
        jmp .arpspd
.arpsel: sta v_arpptr,x
        lda v_arpsspd,x
.arpspd:
#endif
        sta v_arpspd,x
#ifndef ARP_SF2
        clc                          // the counter from the speed + 1: the first row as long as every
        adc #1                       //   other, from frame 1 -- frame 0 is the note-init frame, which
#endif                               //   writes no pitch. ARP_SF2: driver 11's own count, a frame less
        sta v_arptime,x
        lda #$80                     // frame 1's wave row states a note (`encode_wave`), and where it
        sta v_arpown,x               //   is relative 0 it takes the first row's offset from v_arpoff
        sty tmp                      // The trigger row states no note, so the arp owns until one
        ldy v_arpptr,x               //   does -- and row 0's own offset has to be in v_arpoff before
        beq .arpnone                 //   the walker reads it, which needs Y off the record for two
        lda atab-1,y                 //   instructions (the ACCENT block below is tmp's next user)
        jmp .arpset
.arpnone:
        lda #0                       // a record with no arp program contributes offset 0, and
.arpset:                             //   every record in the song reads v_arpoff at .wavefreq's
        sta v_arpoff,x               //   relative-0 path -- a stale byte here detunes a voice that
        ldy tmp                      //   has no arpeggio at all
#endif
#ifdef ADSR_SF2
#ifdef NST_ON
        jsr nst_cls                  // (NST_ON: whether the note had a window, as the fetch found it)
        and #$c0
        bne .cadaver
#else
#ifdef NOHR
.fnh2:  cpy #FIRSTNOHR               // ADSR_SF2: a hard-restarted note takes GT2's own order --
        bcs .cadaver                 //   SR, AD, [the command], then the gate, and nothing after.
#elif defined(LEGATO_INS) && (defined(NST_H) || defined(NST_R))
        cpy #FIRSTLEGATO             // (a legato record's note had no window either, and is written as one a switch
        bcs .cadaver                 //   took it from)
#endif
#if defined(NST_H) || defined(NST_R)
        lda v_nst,x                  //   (nor had one a switch took the window from: either bit)
        and #NST_NW
        bne .cadaver
#endif
#endif
        lda ins_sr,y                 //   A no-HR note keeps Cadaver's order below: it has no
#ifdef ACCENT
        ldy v_newacc,x               //   window, so a pre-gate SR write there meets the envelope
        beq .noacc2                  //   prescaler's wrap, and the gate-on can come late
        and #$0f                     //   (the accent: as at .noacc).
        sta tmp
        tya
        and #$f0
        ora tmp
        sta tmp
        lda #0
        sta v_newacc,x
        lda tmp
.noacc2:
#endif
        sta SID+6,x
        ldy v_instr,x
        lda ins_ad,y
        sta SID+5,x
#ifdef CMDS
        ldy v_newcmd,x               // the command before the gate: GT2 runs a pattern command
        beq .gate2                   //   ahead of its buffered write, so an ADSR command's value
.cmd3:  lda cmd_lo,y                 //   is the one live at the gate
        sta .cj3+1
#ifndef CMD_LOW
        lda cmd_hi,y
        sta .cj3+2
#endif
.cj3:   jsr cmd_page
#ifdef CMD2
        ldy v_newcmd2,x              // CMD2: the second prefix, before the gate as well
        beq .cclr3
        lda #0
        sta v_newcmd2,x
        beq .cmd3                    // always
.cclr3:
#endif
        lda #0
        sta v_newcmd,x
#ifdef FX_LATE
        lda v_fx,x                   // FX_LATE: a command on a triggering note already starts its effect
        and #$f7                     //   on the next frame -- the init frame steps none, as driver 11's
        sta v_fx,x                   //   trigger jumps $1388 -> $1569 past it -- so no second frame's wait.
#endif                               //   The late bit alone: a bend line's own number is 16 here
#endif
.gate2:
        lda v_wave,x
        and v_gate,x
        sta SID+4,x
        rts
.cadaver:
#endif
#ifndef GATE_FIRST
        lda ins_ad,y                 // Cadaver order: AD with decay masked,
        and #$f0                     // then control (gate on), AD in full, SR after the gate
        sta SID+5,x
        lda v_wave,x
        and v_gate,x
        sta SID+4,x
#endif
        lda ins_ad,y
        sta SID+5,x
        lda ins_sr,y
#ifdef ACCENT
        ldy v_newacc,x
        beq .noacc
        and #$0f                     // accent: the high nibble replaces the sustain (one note)
        sta tmp
        tya
        and #$f0
        ora tmp
        sta tmp
        lda #0
        sta v_newacc,x               // consumed: one note only
        lda tmp
.noacc:
#endif
        sta SID+6,x
#ifdef CMDS
        ldy v_newcmd,x               // the command, after the init (GT order)
        beq .nocmd
.cmd4:  lda cmd_lo,y                 // 16-bit handler address: no page pinning
        sta .cj+1
#ifndef CMD_LOW
        lda cmd_hi,y                 //   (CMD_LOW: every handler shares cmd_page's page, so
        sta .cj+2                    //   only the low byte is patched -- checked per build, below)
#endif
.cj:    jsr cmd_page
#ifdef CMD2
        ldy v_newcmd2,x              // CMD2: the second prefix, after the first
        beq .cclr4
        lda #0
        sta v_newcmd2,x
        beq .cmd4                    // always
.cclr4:
#endif
        lda #0
        sta v_newcmd,x
#ifdef FX_LATE
        lda v_fx,x                   // FX_LATE: as at .cclr3 -- a triggering note's command starts its
        and #$f7                     //   effect on the next frame already
        sta v_fx,x
#endif
.nocmd:
#endif
        rts                          // the init frame does nothing else (registers written above)

#ifdef CMDS
// ---- apply_cmd: the host's entry (a seek replays the sticky command rows through it):
// X = voice*7, Y = command row; runs the handler exactly as a tick would.  On no
// player path -- the three tick-frame dispatch sites stay inline, a jsr/rts through here would
// cost 12 c per command tick.
apply_cmd:
        lda cmd_lo,y
        sta .j+1
        lda cmd_hi,y
        sta .j+2
.j:     jmp cmd_page
#endif

// ---- command handlers: entered with Y = row, X = voice ---------------------------------------
// Reached through the 16-bit cmd_lo/cmd_hi dispatch, so the page holds no rule for them; the
// `align` keeps the effect block below at a fixed offset from a page, whatever the code above it.
#ifndef PAD_TRIM
        align 256                    // (PAD_TRIM: no alignment -- the bytes over layout)
#endif
#ifdef CMD_PAD
        @ = @ + CMD_PAD              // (CMD_PAD: bytes that move the handlers into one page under CMD_LOW)
#endif
cmd_page:
#ifdef CMD_SWING
c_swing:                             // p1 = swing table (low byte), p2 = length; resets the phase
        lda cmd_p1,y
        sta play.swld+1
        lda cmd_p2,y
        sta play.swlen+1
        lda #0
        sta swing_idx
        rts
#endif
#ifdef CMD_TEMPO
c_tempo:                             // same reload, phase kept
        lda cmd_p1,y
        sta play.swld+1
        lda cmd_p2,y
        sta play.swlen+1
        rts
#endif
#ifdef CMD_ADSR
c_adsr:                              // this note's AD/SR, written after the init
        lda cmd_p1,y
        sta SID+5,x
        lda cmd_p2,y
        sta SID+6,x
        rts
#endif
#ifdef CMD_CUTOFF
c_cutoff:
        lda cmd_p1,y
        sta play.fcut+1
        rts
#endif
#ifdef CUT_START
c_cutstart:                          // a cutoff command on the step of a note that restarted the cutoff
        lda cmd_p2,y                 //   program, run after its init (the packer puts it after the voice
        sta foff                     //   that restarts): p2 is p1 less the instrument's Start, so the
        lda cmd_p1,y                 //   program's own head row, a jump to the Start, lands on p1 with
        sta play.fcut+1              //   every jump after it. p1 here is for a seek, whose replay leaves
        rts                          //   the walker stopped on it as on a plain cutoff
#endif
#ifdef CMD_VIB
c_vib:                               // enter a vibrato curve at row p1
        lda cmd_p1,y
        sta v_param,x
        lda #5
        sta v_fx,x
        lda #0
        sta v_vibtime,x
        rts
#endif
#ifdef CMD_FX
c_fx:                                // CMD_FX: GT's 1XY/2XY/3XY as the player's own slides -- p1 = the
        lda cmd_p1,y                 //   effect number (2 up, 6 down, 3 toneporta), p2 = the speed-table
#ifdef FX_LATE                       //   index. The vibrato (4XY, SF2's T1) is c_vibset's
        ora #8                       // FX_LATE (SidFactory2's rule): the effect starts the next frame, as
#endif                               //   driver 11 dispatches a row's command after its effect has run
        sta v_fx,x
        lda cmd_p2,y
        sta v_param,x
#ifndef VIB_SF2
        lda cmd_p1,y                 // GT (gplay.c:596-606): a portamento row (fx 2 / 6) resets the
        cmp #3                       //   vibrato phase; a toneporta (3) carries it on. VIB_SF2: driver 11
        beq .fxdone                  //   never resets the phase
        lda #0
        sta v_vibtime,x
.fxdone:
#endif
        rts
#endif
#ifdef CMD_VIBSET
c_vibset:                            // CMD_VIBSET: the Vibrato's command --
        lda cmd_p1,y                 //   p1 = the rate (leg - 2) with bit 7 = the depth follows the note,
        and #$7f                     //   p2 = the depth. The voice takes them for the sounding note; the
        sta v_param,x                //   next note starts from its instrument again
        lda cmd_p2,y
        sta v_vdepth,x
        lda cmd_p1,y
        and #$80
#ifdef VIB_SF2
        sta v_vibdelay,x             // the flag. VIB_SF2: the command ends a pending delay -- it starts
#else                                //   through fx 1, whose countdown would hold it until the delay's end
        sta tmp
        lda v_vibdelay,x             // the flag; a pending delay is kept for a 000 back to fx 1 (GT's
        and #$7f                     //   4XY never counts it), and the command itself waits for none
        ora tmp
        sta v_vibdelay,x
#endif
#ifdef VIB_SF2
        lda #0                       // VIB_SF2: driver 11 re-seeds the phase on its command ($12b7-$12c7):
        sta v_vibtime,x              //   a fresh start -- fx 1 with the delay spent takes the half step of
        lda #1                       //   an odd leg (VIB_CENTRE) and becomes fx 4 -- a frame late under
#ifdef FX_LATE                       //   FX_LATE, as c_fx's effects are
        ora #8
#endif
#else
        lda #7                       // GoatTracker carries the phase (gplay.c:596-606): fx 7 recomputes the
#endif                               //   step on the next effect frame and runs on as fx 4
        sta v_fx,x
        rts
#endif
#ifdef CMD_VSKIP
c_vskip:                             // CMD_VSKIP (CMD_FX kind 8): after the note init, its
#ifdef FX_VIB                        //   instrument vibrato becomes fx 8 -- the step on the note's own
        jsr vibstep                  //   fetch frame waits, and fx 9 takes two on the frame after. fx 8/9
#endif                               //   exist only beside GoatTracker's vibrato rules; pack3 refuses the command
        lda #8                       //   elsewhere (only a build with every code path forced on has it without FX_VIB).
        sta v_fx,x                   //   The step is cached here: fx 8 never passes fx_1's start
        rts
#endif
#ifdef CMD_FILTER
c_filter:                            // p1 = res/routing, p2 = passband bits; p1 = 0 stops the program
        lda cmd_p2,y                 //   (GT's B00 -> FILTER 0)
        bmi .keepft                  // FILTER_KEEP, lowered $80: the pass band stays, as GT's Bxy
        sta play.ftype+1             //   leaves it (+2 bytes; +2 c storing, -1 keeping)
.keepft:
        lda cmd_p1,y
        sta play.fctl+1
        pha
        and #$0f
        sta flt_rout                 // the routing stays for every SETF row after
        pla
#ifdef FILTER
        bne +
        sta play.fstep+1
#ifdef MS_FILT
        sta ms_fv                    // MS_FILT: a stopped program steps on no pass
#endif
:
#endif
        rts
#endif
#ifdef CMD_VOL
c_vol:
        lda cmd_p1,y
        sta play.fvol+1
        rts
#endif
#ifdef CMD_MARK
c_mark:
        lda cmd_p1,y
        sta v_mark,x
        rts
#endif
#ifdef CMD_AD
c_ad:                                // CMD_AD / CMD_SR: one half of the envelope, as an
        lda cmd_p1,y                 // automation seat carries it
        sta SID+5,x
        rts
#endif
#ifdef CMD_SR
c_sr:
        lda cmd_p1,y
        sta SID+6,x
        rts
#endif
#ifdef CMD_FXP
c_fxp:                               // CMD_FXP (GT's 8XY -- effect position): the
        lda cmd_p1,y                 //   wave cursor re-points to merged row p1 (1-based) and
        sta v_waveptr,x              //   that row walks on this very frame (the tick's `jmp chan`
        lda #0                       //   / the init's plain frame), as GT executes the row it
        sta v_wavetime,x             //   jumps to.  12 c.
        rts
#endif
#ifdef CMD_RPP
c_rpp:                               // CMD_RPT pulse (the re-point commands): GT's 9XY off a note
        lda cmd_p1,y                 //   row -- the pulse program at p1 (0 = stopped) from this frame
        sta v_pulseptr,x
        lda #0
        sta v_plleft,x
        rts
#endif
#ifdef CMD_ARP
c_arp:                               // the ARP command on a note's row, after its init: p1 = the
#ifdef ARP_STICKY                    //   program's first row (1-based in atab), p2 = frames-1 a row
        lda cmd_p1,y
        sta v_arpsel,x               // ARP_STICKY: the voice's later notes take it too
        lda cmd_p2,y
        sta v_arpsspd,x
#endif
#endif
#if defined(CMD_ARP) || defined(CMD_ARPCLR)
c_arp1:                              // seeded exactly as the note init seeds a record's, so the note
        lda cmd_p2,y                 //   plays it as an instrument with this program would
        sta v_arpspd,x
#ifndef ARP_SF2
        clc
        adc #1
#endif
        sta v_arptime,x
        lda cmd_p1,y
        sta v_arpptr,x
        beq .z                       // CMD_ARPCLR's record has no program: offset 0, as .arpnone
        tay
        lda atab-1,y
.z:     sta v_arpoff,x
        rts
#endif
#ifdef CMD_ARPCLR
c_arpclr:                            // ARP_STICKY's empty ARP on a note's row: later notes take their
        lda #0                       //   own arpeggio again, and so does this one -- p1/p2 its record's,
        sta v_arpsel,x               //   which the packer reads off the note
        beq c_arp1                   // always
#endif
#ifdef CMD_ARPM
c_arpm:                              // the ARP command off a note: p1 = the row BEFORE the program's
#ifdef ARP_STICKY                    //   first, p2 = frames-1 a row
        lda cmd_p1,y
        clc
        adc #1
        sta v_arpsel,x               // ARP_STICKY: the selection is the program's own first row
        lda cmd_p2,y
        sta v_arpsspd,x
#endif
#endif
#if defined(CMD_ARPM) || defined(CMD_ARPCLRM)
c_arpm1:                             // the walk steps onto the program's first row this very frame
        lda cmd_p2,y                 //   (the tick's `jmp chan`) and writes its pitch where the
        sta v_arpspd,x               //   arpeggio owns it, so that row lasts a whole step from here
        lda #0
        sta v_arptime,x
        lda cmd_p1,y                 // never 0: a record with no program comes as the packer's
        sta v_arpptr,x               //   one-step 0, whose first step writes the note's own pitch
        rts
#endif
#ifdef CMD_ARPCLRM
c_arpclrm:                           // ARP_STICKY's empty ARP off a note: later notes take their own
        lda #0                       //   arpeggio again, and so does the sounding one -- p1/p2 its
        sta v_arpsel,x               //   record's, which the packer reads off the voice's last note
        beq c_arpm1                  // always
#endif
#ifdef CMD_RPF
c_rpf:                               // CMD_RPT filter: GT's AXY off a note row -- the program at
        lda cmd_p1,y                 //   p1 seized from any voice (GT's one filter state), page p2
        sta play.fstep+1
#ifdef MS_FILT
        lda vbit,x                   // MS_FILT: the program steps on the passes of the voice that seized it
        sta ms_fv
#ifdef MS_CLASS
#ifdef MS_LANES
        lda v_rf,x                   // MS_CLASS: in the class the sounding instrument steps the cutoff in
#else
        lda v_rc,x
#endif
        sta ms_fc
#endif
#endif
#ifdef FILT_PAGES
        lda cmd_p2,y
        bne .fp1
        lda #(ftab-1)>>8
        sta play.r1+2
        sta play.fnext+2
        lda #(ftab)>>8
        sta play.r2+2
        sta play.fset+2
        sta play.r5+2
        sta play.fjump+2
        lda #(ftab+1)>>8
        sta play.r3+2
#ifdef FILT_LO
        sta play.r6+2                // FILT_LO: the Set's low byte shares .r3's page
#endif
        jmp .fpd
.fp1:   lda #(ftab+255)>>8
        sta play.r1+2
        sta play.fnext+2
        lda #(ftab+256)>>8
        sta play.r2+2
        sta play.fset+2
        sta play.r5+2
        sta play.fjump+2
        lda #(ftab+257)>>8
        sta play.r3+2
#ifdef FILT_LO
        sta play.r6+2
#endif
.fpd:
#endif
        lda #0
        sta play.ftime+1
#ifdef CUT_START
        sta foff                     // CUT_START: a program entered here is not the note's own, so it plays its jumps as written
#endif
        rts
#endif
#ifdef CMD_FROUTE
c_frout:                             // CMD_FROUTE: SF2's per-voice filter mask changed -- the
        lda cmd_p1,y                 //   sticky routing nibble takes it and $d417 is rebuilt from the last
        sta flt_rout                 //   SETF row's own byte (res | the program's channel bits) | the mask,
        ora flt_last                 //   exactly the driver's publish ($165f: byte 2 | $1779).  17 c
        sta play.fctl+1
        rts
#endif
#ifdef CMD_FXRESET
c_fxreset:                           // CMD_FXRESET: GT's 000 after a 1XY-4XY row --
        ldy v_instr,x                //   the slot returns to the instrument's own effect, exactly
        lda ins_fx,y                 //   as a glide's arrival chains back.  Stops a
#ifdef FX_VIB
        cmp #1                       //   toneporta mid-slide, restores the instrument Vibrato with
        bne .fxr                     //   its phase carried on (gplay.c: CMD_DONOTHING falls into the
        lda v_vibdelay,x             //   vibrato case with vibtime as it stands): a spent
        and #$7f                     //   delay goes to fx 7 -- the step recomputed from the record's
        bne .fxr1                    //   depth, the phase kept -- and a pending one back to fx 1's
        lda #7                       //   countdown, whose expiry is a fresh start
        bne .fxr
.fxr1:  lda #1
#endif
.fxr:   sta v_fx,x
        lda ins_vparam,y
        sta v_param,x
#ifdef FX_VIB
        lda ins_vdepth,y
        sta v_vdepth,x
        lda ins_vdelay,y             // the record's follows flag over whatever delay is still pending
        and #$80
        sta tmp
        lda v_vibdelay,x
        and #$7f
        ora tmp
        sta v_vibdelay,x
#endif
        rts
#endif
cmd_end:
#ifdef CALCSPEED
calcspeed:                           // CALCSPEED: a note-relative speed-table entry (bit 7 of
        lda spd_r-1,y                //   its first byte): the rate is (freq[note+1] - freq[note]) >>
        sta cs_shift                 //   the second byte, GoatTracker's own rule (gplay.c:1005-1050).
        ldy v_note,x                 //   Y = the index on entry, clobbered; -> ZP/ZP+1
        sec
        lda freq_lo+1,y
        sbc freq_lo,y
        sta ZP
        lda freq_hi+1,y
        sbc freq_hi,y
        sta ZP+1
        ldy cs_shift
        beq .csdone
.cssh:  lsr ZP+1
        ror ZP
        dey
        bne .cssh
.csdone: rts
#endif
#ifdef FX_VIB
vibstep:                             // the voice's (X) cached Vibrato step -> ZP/ZP+1 and v_vstlo/hi
        lda v_vdepth,x               //   Absolute: the depth byte itself.
        ldy v_vibdelay,x             //   Following the note (v_vibdelay bit 7): the semitone at v_note,
        bmi .rel                     //   freq[n+1] - freq[n], >> k and x m/8, with k = 15 - (d >> 3) and
        sta ZP                       //   m = 8 + (d & 7) -- every import is m = 8, a pure shift, and the
        sta v_vstlo,x                //   mantissa is the three shifted adds below (bit 2 of m - 8 adds
        lda #0                       //   the base >> 1, bit 1 >> 2, bit 0 >> 3). Y clobbered
        sta ZP+1
        sta v_vsthi,x
        rts
.rel:   sta tmp
        ldy v_note,x
        sec
        lda freq_lo+1,y
        sbc freq_lo,y
        sta ZP
        lda freq_hi+1,y
        sbc freq_hi,y
        sta ZP+1
        lda tmp
        lsr
        lsr
        lsr
        eor #$0f                     // k = 15 - (d >> 3)
        tay
        beq .vsk0
.vsk:   lsr ZP+1
        ror ZP
        dey
        bne .vsk
.vsk0:  lda tmp
        and #7                       // m - 8
        beq .vsdone
        sta tmp
        lda ZP+1
        lsr
        sta vs_t+1
        lda ZP
        ror
        sta vs_t                     // the base >> 1
        lda tmp
        and #4
        beq .vsm2
        jsr .vsadd
.vsm2:  lsr vs_t+1
        ror vs_t                     // >> 2
        lda tmp
        and #2
        beq .vsm1
        jsr .vsadd
.vsm1:  lsr vs_t+1
        ror vs_t                     // >> 3
        lda tmp
        and #1
        beq .vsdone
        jsr .vsadd
.vsdone: lda ZP
        sta v_vstlo,x
        lda ZP+1
        sta v_vsthi,x
        rts
.vsadd: clc
        lda ZP
        adc vs_t
        sta ZP
        lda ZP+1
        adc vs_t+1
        sta ZP+1
        rts
#endif

// ---- continuous effects: one slot, patched jump; shared 16-bit add tails (GT 350-513) --------
// Page-pinned: the dispatch patches only the low byte of the jmp operand (GT checkpos, 101-146).
#ifndef PAD_TRIM
        align 256                    // (PAD_TRIM: the entries need only share a page, which the check
#endif                               //   after fxtbl still enforces)
#ifdef GLIDE_FUSED2
#define VTAB2 vtab+256               // no parentheses: c2 would read `lda (expr),y` as the indirect mode
fx_7:   lda v_vibtime,x              // GLIDE_FUSED2: fx 5 on the second vibrato page (vtab+256), fused curves only
        bne .mid
        lda VTAB2-1,y
        sta v_vibtime,x
.mid:   clc
        lda v_viblo,x
        adc VTAB2,y
        sta v_viblo,x
        lda v_vibhi,x
        adc VTAB2+1,y
        sta v_vibhi,x
        dec v_vibtime,x
        bne .add
        iny                          // row spent: advance with look-ahead
        iny
        iny
        lda VTAB2-1,y
        cmp #$7f
        beq .jump
        cmp #$ff
        bne .store
        lda #0                       // stop: the slot goes idle
        sta v_fx,x
        tay
        beq .store
.jump:  lda VTAB2,y
        tay
.store: tya
        sta v_param,x
.add:   jmp pulse
#endif
fx_none:
        jmp pulse
#ifdef CMD_BEND
fx_bend: jmp bend_line               // the bend lines' entries, beside fx_none: their bodies sit below every
#endif                               //   other code path's, which together can run past fx_none's page
#ifdef CMD_BENDP
fx_bendpu: jmp bendp_up
fx_bendpd: jmp bendp_dn
#endif
#if defined(CMD_VSKIP) && defined(FX_VIB) && defined(FX_ON_FETCH) && !defined(VIB_SF2) && !defined(VIB_OFFSET) && !defined(FX_LATE)
fx_9:   jmp vskip_9                  // CMD_VSKIP: fx 9's body sits below fxtbl's checks; fx 8 falls into fx_1
#endif
#ifdef FX_LATE
fx_late:                             // FX_LATE (SidFactory2's rule): the frame a CMD_FX ran on steps no
        lda v_fx,x                   //   effect -- driver 11 dispatches the row after its effect -- and
        and #7                       //   the next one steps what c_fx set. SF2 would still step the
        sta v_fx,x                   //   outgoing effect on this frame; c_fx has its v_param already,
        jmp pulse                    //   so a command replacing a running effect loses that one step
#endif
#ifdef FX_VIB
#if defined(CMD_VSKIP) && defined(FX_VIB) && defined(FX_ON_FETCH) && !defined(VIB_SF2) && !defined(VIB_OFFSET) && !defined(FX_LATE)
fx_8:   lda speed_counter            // CMD_VSKIP: pulse's fetch test, before the step instead of after it --
        cmp v_gt,x                   //   a fetch frame skips the step (fx 9 takes two next frame), any
        bne .v8go                    //   other frame steps the instrument Vibrato: its delay, or fx 4
        lda v_dur,x                  //   over the step c_vskip cached (never fx_1's start, which would
        bne .v8go                    //   end fx 8)
        lda #9
        sta v_fx,x
        jmp fetch                    // pulse would pass the same test: straight to its jmp
.v8go:  lda v_vibdelay,x
        and #$7f
        bne fx_1dly
        jmp fx_4
#endif
fx_1dly: dec v_vibdelay,x            // (the follows flag in bit 7 survives: the low seven bits are not 0)
        jmp pulse
fx_1:   lda v_vibdelay,x             // the instrument Vibrato: its delay, then the fresh start -- the step
        and #$7f                     //   cached, the half step of an odd leg under VIB_CENTRE, and fx 4
        bne fx_1dly                  //   from here on. The step is worked out once a note, here,
        jsr vibstep                  //   not on every frame
        lda #4
        sta v_fx,x
#ifdef VIB_CENTRE
        lda v_param,x                // VIB_CENTRE: an odd leg (an odd compare value) takes half a step
        lsr                          //   first, with the phase left at 0 -- SidFactory2's centred wobble
        bcc .v1go                    //   ($12bd's mid-leg seed with $17bc bit 7, spent after one frame)
        lda v_vibtime,x              //   -- on a fresh phase alone: a 000 inside the delay comes back here
        bne .v1go                    //   with the phase its command left, and a kept phase takes none
        lsr ZP+1
        ror ZP
        clc
#ifdef VIB_OFFSET
        jmp vibadd
#else
        jmp freqadd
#endif
#endif
.v1go:  jmp fx_4.ph4                 // a plain first frame: ZP holds the step
#endif
#ifdef FX_PORTA
fx_2:   lda spd_l-1,y                // portamento up, 16-bit rate
#ifdef CALCSPEED
        bmi .rel
#endif
        sta ZP+1
        lda spd_r-1,y
        sta ZP
        clc
        jmp freqadd
#ifdef CALCSPEED
.rel:   jsr calcspeed                //   (a local label lives under its global one: fx_2's own)
        clc
        jmp freqadd
#endif
fx_6:   lda spd_l-1,y                // portamento down
#ifdef CALCSPEED
        bmi .rel
#endif
        sta ZP+1
        lda spd_r-1,y
        sta ZP
        sec
        jmp freqsub
#ifdef CALCSPEED
.rel:   jsr calcspeed                //   (a local label lives under its global one: fx_6's own)
        sec
        jmp freqsub
#endif
#endif
#ifdef GLIDE
fx_3:
#ifdef TIE_GT
        tya                          // TIE_GT: speed 0 is GT's tie, a snap to the note on
        beq .found                   //   every effect frame (altplayer3.s mt_effect_3 `tya / beq`)
#endif
        lda spd_l-1,y                // toneporta / glide toward v_note at a 16-bit rate
#ifdef CALCSPEED
        bmi .nrel3
#endif
        sta ZP+1
        lda spd_r-1,y
        sta ZP
.nrel3go:  sec
        ldy v_note,x
        lda v_freqlo,x
        sbc freq_lo,y
        pha
        lda v_freqhi,x
        sbc freq_hi,y
        tay
        pla
        bcs .down
        adc ZP
        tya
        adc ZP+1
        bpl .found
#if defined(VIB_OFFSET) || (defined(FX_VIB) && defined(FX_CVIB))
        jmp freqadd                  // VIB_OFFSET: vibadd/vibsub sit between here and the tails,
#else                                //   which puts them past a branch's reach (+1 c per sliding frame);
        bmi freqadd                  //   FX_VIB + FX_CVIB (SidFactory2's delayed vibrato): fx_4 and fx_5
#endif                               //   between them do the same
.down:  sbc ZP
        tya
        sbc ZP+1
        bmi .found
#if defined(VIB_OFFSET) || (defined(FX_VIB) && defined(FX_CVIB))
        jmp freqsub
#else
        bpl freqsub
#endif
.found: ldy v_note,x
#ifdef VIB_OFFSET
        lda freq_lo,y                // VIB_OFFSET: arrival snaps to the target and chains back to
        sta v_freqlo,x               //   the instrument's own effect (fx := ins_fx,
        lda freq_hi,y                //   param := ins_vparam), which under this axis is the vibrato
        sta v_freqhi,x               //   that runs in the offset.  Not `jmp wavenote`: that path
        ldy v_instr,x                //   re-enters the dispatch and would loop inside the frame.
        lda ins_fx,y
        sta v_fx,x
        lda ins_vparam,y
        sta v_param,x
#ifdef FX_VIB
        lda ins_vdepth,y             // the Vibrato's depth and follows flag, as c_fxreset restores them;
        sta v_vdepth,x               //   fx 1's delay countdown resumes and its expiry is a fresh start
        lda ins_vdelay,y
        and #$80
        sta tmp
        lda v_vibdelay,x
        and #$7f
        ora tmp
        sta v_vibdelay,x
#endif
        lda #0
        sta v_vibtime,x
        jmp pulse
#else
#if RT_SKIP
        jmp wavenote
#else
#ifndef VIB_SF2
        lda #0                       // RT_SKIP 0 without VIB_OFFSET: wavenote's
        sta v_vibtime,x              //   work, then straight to pulse. wavenote falls into chan_done,
#endif                               //   (VIB_SF2: no phase reset, as at wavenote itself)
        lda freq_lo,y                //   whose fetch test is the one `.wavedone` already ran before
        sta v_freqlo,x               //   the effect: on a fetch frame (fetch -> chan.fx) it would fetch
        lda freq_hi,y                //   again and loop inside the frame -- a play call that never
        sta v_freqhi,x               //   returns
        jmp pulse
#endif
#endif
#ifdef CALCSPEED
.nrel3:    jsr calcspeed
        jmp .nrel3go
#endif
#endif
#ifdef FX_VIB
fx_7:   jsr vibstep                  // fx 7: the step again, the phase kept -- a tie, a WAVE_ACC row, a
        lda #4                       //   000 or a GT command moved the note or the depth under a running
        sta v_fx,x                   //   Vibrato, under every origin's rules. This frame runs as fx 4
        jmp fx_4.ph4                 //   on vibstep's ZP step
fx_4:   lda v_vstlo,x                // the Vibrato: GoatTracker's phase
        sta ZP                       //   machine (gplay.c 781-800) over the step vibstep cached -- the
        lda v_vsthi,x                //   depth itself, or the note's semitone scaled where the depth
        sta ZP+1                     //   follows the note. v_param is the rate: the compare value, leg - 2
.ph4:   lda v_vibtime,x
        bmi .nodir
        cmp v_param,x
        bcc .nodir2
        beq .nodir
        eor #$ff
.nodir: clc
.nodir2:
        adc #2
        sta v_vibtime,x
        lsr
#ifdef VIB_OFFSET
        bcc vibadd
        bcs vibsub
#else
        bcc freqadd
        bcs freqsub
#endif
#endif
#ifdef FX_CVIB
fx_5:   lda v_vibtime,x              // curve vibrato: Y = cursor; Ramp rows accumulate into the frequency
        bne .mid
        lda vtab-1,y
        sta v_vibtime,x
.mid:   clc                          // the row's delta added straight from the table, before the
#ifdef VIB_OFFSET
        lda v_viblo,x                //   cursor moves (the same row either way): no ZP round trip
        adc vtab,y
        sta v_viblo,x
        lda v_vibhi,x
        adc vtab+1,y
        sta v_vibhi,x
#else
        lda v_freqlo,x
        adc vtab,y
        sta v_freqlo,x
        lda v_freqhi,x
        adc vtab+1,y
        sta v_freqhi,x
#endif
        dec v_vibtime,x
        bne .add
        iny                          // row spent: advance with look-ahead
        iny
        iny
        lda vtab-1,y
        cmp #$7f
        beq .jump
        cmp #$ff
        bne .store
        lda #0                       // stop: the slot goes idle
        sta v_fx,x
        tay
        beq .store
.jump:  lda vtab,y
        tay
.store: tya
        sta v_param,x
.add:
#if defined(MS_LANES) && !defined(FX_ON_FETCH) && !defined(PULSE_SKIP_TICK)
        lda speed_counter            // MS_LANES: a pass's Vibrato curve hands on to the pass's pulse gate
        bpl .addf                    //   (the plain order's pulse tests nothing; the other two test it there)
        jmp chan.msxp
.addf:
#endif
        jmp pulse
#endif
#if defined(VIB_OFFSET) && defined(FX_VIB)
vibadd: lda v_viblo,x                // VIB_OFFSET: fx 4 walks the offset; the frequency is untouched
        adc ZP
        sta v_viblo,x
        lda v_vibhi,x
        adc ZP+1
        sta v_vibhi,x
        jmp pulse
vibsub: lda v_viblo,x
        sbc ZP
        sta v_viblo,x
        lda v_vibhi,x
        sbc ZP+1
        sta v_vibhi,x
        jmp pulse
#endif
#ifdef FX_TAILS
freqadd:
        lda v_freqlo,x
        adc ZP
        sta v_freqlo,x
        lda v_freqhi,x
        adc ZP+1
        jmp fxdone
freqsub:
        lda v_freqlo,x
        sbc ZP
        sta v_freqlo,x
        lda v_freqhi,x
        sbc ZP+1
fxdone: sta v_freqhi,x               // an effect frame is never a fetch frame: straight to pulse
fxjmp:  jmp pulse                    // (CMD_VSKIP's fx 9 aims this at its second step for one pass)
#endif
#ifdef CMD_BEND
// CMD_BND: a pitch-bend line -- fx_3's arithmetic aimed at v_btlo/hi, a frequency pack3
// worked out from the song's own pitches, instead of at the note's. It lands on that frequency
// whatever the frame rules, snaps there and gives the slot back to the instrument's own effect, so a
// held bend is exact and the instrument's vibrato resumes around it. Entered from fx_bend; Y = the
// rate's speed-table entry (v_param)
bend_line:
        lda spd_l-1,y
        sta ZP+1
        lda spd_r-1,y
        sta ZP
        sec
        lda v_freqlo,x
        sbc v_btlo,x
        pha
        lda v_freqhi,x
        sbc v_bthi,x
        tay
        pla
        bcs .down
        adc ZP
        tya
        adc ZP+1
        bcs .found                   // arrival off the carry, not the sign: by the sign a frame half the
        jmp freqadd                  //   register or more from the end -- a wave row's +48 on a C-3, which
.down:  sbc ZP                       //   VIB_OFFSET runs the effect on -- would read as arrived and end the
        tya                          //   line on its first call. The same branch, bytes and cycles
        sbc ZP+1
        bcc .found
        jmp freqsub
.found: lda v_btlo,x
        sta v_freqlo,x
        lda v_bthi,x
        sta v_freqhi,x
        jsr c_fxreset
        jmp pulse
#endif
fx_end:
// The absent entries dispatch to fx_none: no song event can reach them, and the table below
// stays eight entries wide so v_fx's numbering never moves -- sixteen under FX_LATE, whose
// entries 8-15 are the one frame a CMD_FX-started effect waits.
#ifndef FX_VIB
#define fx_1 fx_none
#define fx_4 fx_none
#endif
#ifndef FX_PORTA
#define fx_2 fx_none
#define fx_6 fx_none
#endif
#ifndef GLIDE
#define fx_3 fx_none
#endif
#if defined(GLIDE_FUSED2) && defined(FX_VIB)
#error GLIDE_FUSED2's second-page fx 7 and the Vibrato's recompute fx 7 cannot share a song (pack3 refuses the pair)
#endif
#if !defined(GLIDE_FUSED2) && !defined(FX_VIB)
#define fx_7 fx_none                 // (FX_VIB has its own fx_7: the step again, the phase kept)
#endif
#ifndef FX_CVIB
#define fx_5 fx_none
#endif
// chan.fxj's dispatch patches the low byte of its jmp operand only (fxtbl), so every entry must
// share fx_none's page; the tails may cross (they are reached by branches, never by the table).
// Checked after the block it measures, in c2's own C++ (c2's README, "Logging, warnings &
// errors"): a moved entry aborts the assembly instead of dispatching into the wrong page.  The
// flat form carries the same check as an `.assert` for the in-process assembler.
        if (((fx_1 ^ fx_none) | (fx_2 ^ fx_none) | (fx_3 ^ fx_none) | (fx_4 ^ fx_none) | (fx_5 ^ fx_none) | (fx_6 ^ fx_none) | (fx_7 ^ fx_none)) & $ff00)
            c2_error("effect entries cross a page: fx_none=$%04x fx_end=$%04x", int(fx_none), int(fx_end));
#ifdef FX_LATE
        if ((fx_late ^ fx_none) & $ff00)
            c2_error("fx_late crosses fx_none's page: fx_none=$%04x fx_late=$%04x", int(fx_none), int(fx_late));
#endif
#ifdef CMD_LOW
        if (((cmd_end - 1) ^ cmd_page) & $ff00)
            c2_error("command handlers cross a page under CMD_LOW: cmd_page=$%04x cmd_end=$%04x", int(cmd_page), int(cmd_end));
#endif
#ifdef CMD_BEND
        if ((fx_bend ^ fx_none) & $ff00)
            c2_error("fx_bend crosses fx_none's page: fx_none=$%04x fx_bend=$%04x", int(fx_none), int(fx_bend));
#endif
#ifdef CMD_BENDP
        if (((fx_bendpu ^ fx_none) | (fx_bendpd ^ fx_none)) & $ff00)
            c2_error("the pitch bend's entries cross fx_none's page: fx_none=$%04x fx_bendpd=$%04x", int(fx_none), int(fx_bendpd));
#endif
#if defined(CMD_VSKIP) && defined(FX_VIB) && defined(FX_ON_FETCH) && !defined(VIB_SF2) && !defined(VIB_OFFSET) && !defined(FX_LATE)
        if (((fx_8 ^ fx_none) | (fx_9 ^ fx_none)) & $ff00)
            c2_error("CMD_VSKIP's effect entries cross fx_none's page: fx_none=$%04x fx_9=$%04x", int(fx_none), int(fx_9));
// CMD_VSKIP: a note whose vibrato step would land on its own fetch frame -- the frame
// that also fetches the other voices -- takes that step one frame late, two steps on the frame
// after, so the pitch lags one step for exactly one frame and rejoins its path. Opt-in per note.
vskip_9:
        lda v_vibdelay,x
        and #$7f
        beq .two
        lda #1                       // still in its delay: an ordinary frame of fx 1's countdown
        sta v_fx,x
        jmp fx_1
.two:   lda #4                       // the plain instrument Vibrato again from the next frame, over
        sta v_fx,x                   //   the step c_vskip cached
        lda #(.again & 255)          // fxdone's jmp comes back here once, for the second step
        sta fxjmp+1
        lda #(.again >> 8)
        sta fxjmp+2
        jmp fx_4
.again: lda #(pulse & 255)
        sta fxjmp+1
        lda #(pulse >> 8)
        sta fxjmp+2
        jmp fx_4.ph4                 // the step (ZP) is still the first step's
#endif
#ifdef CMD_BEND
c_bend:                              // CMD_BND: a bend line starts -- p1 = the rate's speed-
        lda cmd_p1,y                 //   table entry, p2 = the entry holding the frequency the line ends
        sta v_param,x                //   on. Here rather than among cmd_page's handlers, so the effect
        lda cmd_p2,y                 //   block does not move; the 16-bit dispatch reaches it anywhere
        tay
        lda spd_r-1,y
        sta v_btlo,x
        lda spd_l-1,y
        sta v_bthi,x
        lda #(fxtbl_bend - fxtbl)
        sta v_fx,x
        rts
#endif
#ifdef CMD_BENDP
// CMD_BENDP (the Bend lines setting's Pitch): a bend line straight in pitch. A constant ratio a call
// is a step proportional to the frequency, so between two 256-unit boundaries the step is constant
// and at each one the register's low byte carries over, the step grows by the record's K (shrinks,
// going down). pack3 picks the step and K by running this walk exactly (bend::pitch_walk) over the
// calls its probe run measured, and the last call snaps onto the target. Y = v_param = the record.
bendp_up:
        clc                          // (v_freqhi : v_freqlo : v_bpfrac) += the step, 8.8
        lda v_bpfrac,x
        adc v_bpslo,x
        sta v_bpfrac,x
        lda v_freqlo,x
        adc v_bpshi,x
        sta v_freqlo,x
        bcc .count
        inc v_freqhi,x
        clc
        lda v_bpslo,x
        adc bnp_klo-1,y
        sta v_bpslo,x
        lda v_bpshi,x
        adc bnp_khi-1,y
        sta v_bpshi,x
.count: dec v_bpcnt,x
        beq bendp_land
        jmp pulse
bendp_dn:
        sec
        lda v_bpfrac,x
        sbc v_bpslo,x
        sta v_bpfrac,x
        lda v_freqlo,x
        sbc v_bpshi,x
        sta v_freqlo,x
        bcs .count
        dec v_freqhi,x
        sec
        lda v_bpslo,x
        sbc bnp_klo-1,y
        sta v_bpslo,x
        lda v_bpshi,x
        sbc bnp_khi-1,y
        sta v_bpshi,x
.count: dec v_bpcnt,x
        beq bendp_land
        jmp pulse
bendp_land:
        lda v_btlo,x
        sta v_freqlo,x
        lda v_bthi,x
        sta v_freqhi,x
        jsr c_fxreset
        jmp pulse
c_bendpu:                            // p1 = the line's record (step, K, target), p2 = its calls
        lda #(fxtbl_bendp - fxtbl)
        bne c_bendp
c_bendpd:
        lda #(fxtbl_bendp - fxtbl + 1)
c_bendp:
        sta v_fx,x
        lda cmd_p2,y
        sta v_bpcnt,x
        lda cmd_p1,y
        sta v_param,x
        tay
        lda bnp_slo-1,y
        sta v_bpslo,x
        lda bnp_shi-1,y
        sta v_bpshi,x
        lda bnp_qlo-1,y
        sta v_btlo,x
        lda bnp_qhi-1,y
        sta v_bthi,x
        lda #0
        sta v_bpfrac,x
        rts
#endif
#ifdef CMD_BENDL
// CMD_BENDL (Layered pitch): a bend line that rides on top. Its offset walks in its own
// state and loadregs adds it at the write, so v_fx and v_freqlo/hi stay the vibrato's, the commands'
// and the pitch program's. pack3 measures the line's end from the frequency the voice has under the
// line (bend::walk_at's `sets`), counts its calls -- every call but a tick's own, which no frame
// rule moves -- and rates it in 16.8, so the last call lands on the dot's own frame; that call then
// snaps onto the end. p1 = the line's record (rate, end, calls; the bnl_ columns).
c_bendl:
        lda v_blmode,x
        bne .live
        lda #0                       // the note's first line, which leaves from the note's own step:
        sta v_blofr,x                //   no offset yet
        sta v_bllo,x
        sta v_blhi,x
#ifdef GLIDE
        lda v_fx,x                   // and on a glide note it takes over the glide, from where the
        cmp #3                       //   voice is (a slide toward the note, fx 3 -- as c_bend does)
        bne .live
        tya
        pha
        jsr c_fxreset
        pla
        tay
#endif
.live:  lda cmd_p1,y
        tay
        lda bnl_rfr-1,y
        sta v_blrfr,x
        lda bnl_rlo-1,y
        sta v_blrlo,x
        lda bnl_rhi-1,y
        sta v_blrhi,x
        lda bnl_tlo-1,y
        sta v_bltlo,x
        lda bnl_thi-1,y
        sta v_blthi,x
        lda bnl_clo-1,y
        sta v_blclo,x
        lda bnl_chi-1,y
        sta v_blchi,x
        lda #2
        sta v_blmode,x
        rts
// The write under a bend: from loadregs with Y = v_blmode (1 holding, 2 walking)
bendl:
        dey
        beq .add
        lda speed_counter            // a tick's own call takes no step: the line leaves on the call
        beq .add                     //   after its step's, and lands by the call before its end's
#ifdef MULSPEED
        bmi .add                     // MULSPEED: nor does a pass -- a bend line is a slide, once a frame
#endif
        clc
        lda v_blofr,x
        adc v_blrfr,x
        sta v_blofr,x
        lda v_bllo,x
        adc v_blrlo,x
        sta v_bllo,x
        lda v_blhi,x
        adc v_blrhi,x
        sta v_blhi,x
        lda v_blclo,x
        bne .low
        dec v_blchi,x
.low:   dec v_blclo,x
        bne .add
        lda v_blchi,x
        bne .add
        lda v_bltlo,x                // the line's last call: onto its end, exactly
        sta v_bllo,x
        lda v_blthi,x
        sta v_blhi,x
        lda #0
        sta v_blofr,x
        ora v_bllo,x
        ora v_blhi,x
        beq .home                    // ended on the note itself: no offset left to add
        lda #1
.home:  sta v_blmode,x
.add:
#ifdef VIB_OFFSET
        clc                          // the deflection and the offset both
        lda v_freqlo,x
        adc v_viblo,x
        sta ZP
        lda v_freqhi,x
        adc v_vibhi,x
        tay
        clc
        lda ZP
        adc v_bllo,x
        sta SID+0,x
        tya
        adc v_blhi,x
        sta SID+1,x
#else
        clc
        lda v_freqlo,x
        adc v_bllo,x
        sta SID+0,x
        lda v_freqhi,x
        adc v_blhi,x
        sta SID+1,x
#endif
#ifdef GATE_FIRST
        rts
#else
        jmp loadregswaveonly
#endif
#endif
#if defined(INS_ROUTE) || defined(MULSPEED)
vbit:   byte 1,0,0,0,0,0,0,2,0,0,0,0,0,0,4   // the voice's bit at X = 0 / 7 / 14 (routing; MULSPEED's voice sets)
#endif
#ifdef MS_CLASS
ms_vc:  byte MS_VC0,0,0,0,0,0,0,MS_VC1,0,0,0,0,0,0,MS_VC2   // MS_CLASS: each voice's own rate class at X = 0 / 7 / 14
#endif
fxtbl:  byte (fx_none)&255, (fx_1)&255, (fx_2)&255, (fx_3)&255, (fx_4)&255, (fx_5)&255, (fx_6)&255, (fx_7)&255
#if defined(CMD_VSKIP) && defined(FX_VIB) && defined(FX_ON_FETCH) && !defined(VIB_SF2) && !defined(VIB_OFFSET) && !defined(FX_LATE)
        byte (fx_8)&255, (fx_9)&255     // CMD_VSKIP: entries 8 and 9 (refused with FX_LATE, whose rows these are)
#endif
#ifdef FX_LATE
        byte (fx_late)&255, (fx_late)&255, (fx_late)&255, (fx_late)&255, (fx_late)&255, (fx_late)&255, (fx_late)&255, (fx_late)&255
#endif
#ifdef CMD_BEND
fxtbl_bend:                          // CMD_BEND: after every entry above, so its number is (fxtbl_bend -
        byte (fx_bend)&255           //   fxtbl) -- 8, 10 under CMD_VSKIP, 16 under FX_LATE -- whatever code
#endif                               //   paths the song has
#ifdef CMD_BENDP
fxtbl_bendp:                         // CMD_BENDP: up, then down, last of all (the tie's bcc counts on it);
        byte (fx_bendpu)&255, (fx_bendpd)&255   //   16-18 under FX_LATE, whose `and #$f7` leaves them
#endif

code_end:
        if (code_end > BLOB_ADDR)
            c2_error("the player runs into the blob: code_end=$%04x BLOB_ADDR=$%04x", int(code_end), int(BLOB_ADDR));

// ---- the blob: the song, lowered by pack3 (every table, no header) --------------------------
// Guarded: the pre-expanded intermediate the editor assembles in
// process is the player body alone -- the blob is poked at BLOB_ADDR in its binary form, which
// is what lets one assembled body serve every edit that moves no section. c2 never defines
// NO_BLOB, so its build always carries the blob.
#ifndef NO_BLOB
        @ = BLOB_ADDR
#include "song_data.inc"
// The swing tables are read with a one-byte patched base (play.swld), so they live in one page;
// pack3 keeps them in the blob's first page, and this checks it against the label pack3 emits
// after them.
        if (((swing_end - 1) ^ swing_tabs) & $ff00)
            c2_error("swing tables cross a page: swing_tabs=$%04x swing_end=$%04x", int(swing_tabs), int(swing_end));
blob_end:
#ifdef FREQ_GEN
        if (GEN_ADDR < blob_end)
            c2_error("the frequency table's generator is not past the blob: GEN_ADDR=$%04x blob_end=$%04x", int(GEN_ADDR), int(blob_end));
#endif
#endif

#ifdef FREQ_GEN
// ---- freq_gen: the first call's entry. The blob ships zeros where GT's table goes, and this ----
// builds the table there, GT2's PAL one from its top octave down, halving -- exact but for the 18
// notes whose low bit was rounded up in the shipped table (freq_fix, ascending, Y walking it
// downward beside X, parked on the leading $ff) -- and C-0 hand-set ($0117, not the halving's
// $0107), then goes on to init. Past everything the player reads, so the player and the blob sit
// where a shipped table puts them, byte for byte. A host that calls init itself after the first
// call can take these bytes back; a layout may put them in the state, which init then clears.
        @ = GEN_ADDR
freq_gen:
        ldx #11
:       lda freq_seed_lo,x
        sta freq_lo+84,x
        lda freq_seed_hi,x
        sta freq_hi+84,x
        dex
        bpl -
        ldx #83
        ldy #18
.fgen:  lda freq_hi+12,x
        lsr
        sta freq_hi,x
        lda freq_lo+12,x
        ror
        sta freq_lo,x
        txa
        cmp freq_fix,y
        bne +
        inc freq_lo,x
        dey
:       dex
        bne .fgen                    // 83..1; note 0 below
        lda #$17                     // C-0 = GT's index 0 ($0117 in the static table)
        sta freq_lo
        lda #$01
        sta freq_hi
        ldx #31                      // 96 = B-7, $ffff in GT's static table; 97..127 the clamp
:       lda #$ff                     //   fx_3 reads, the same word (v_note is 0..127, the
        sta freq_lo+96,x             //   table 128 entries)
        sta freq_hi+96,x
        dex
        bpl -
        jmp init
freq_seed_lo: byte $71,$42,$89,$4f,$9b,$74,$e2,$f0,$a6,$0e,$33,$20   // notes 84..95, low bytes: gplay.c's static
freq_seed_hi: byte $83,$8b,$93,$9c,$a5,$af,$b9,$c4,$d0,$dd,$ea,$f8   //   table, and high bytes
freq_fix:     byte $ff,1,3,18,20,23,24,29,31,34,38,40,56,64,66,69,74,75,82   // the round-ups, ascending
gen_end:
#endif
