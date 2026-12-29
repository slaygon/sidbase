# SIDbase

![SIDbase's main view: the arrangement on three voices, each voice's scope, and the output](screenshots/sidbase-daw.png)

SIDbase is a music editor for the Commodore 64's SID chip, laid out like a modern DAW: a song is
clips arranged on the SID's three voices, notes are drawn in a piano roll, and instruments are
shaped on lanes and curves. For those who prefer one, there is a tracker view as well.

What you hear while you edit is the real thing. The editor runs SIDbase's own 6502 player on an
emulated 6502 and plays every write it makes to the SID through reSIDfp, at the cycle it makes
it, so the song you hear is the song it exports as a `.sid` file. Songs from GoatTracker 2,
SID Factory II and SID-Wizard can be imported to go on working on them here.

- Home page: https://sidbase.music/
- Help and community: https://slay.radio/sidbase

## Installing  

* **macOs**:
  - Terminal: `curl -fsSL https://sidbase.music/install.sh | sh`
  - Package: https://sidbase.music/download/sidbase-0.7.0.dmg
* **Windows**: https://sidbase.music/download/sidbase-0.7.0-windows-amd64.exe
* **Linux**: `curl -fsSL https://sidbase.music/install.sh | sh`

## Building

SIDbase is written in Rust, with the SID emulation in C++. With a Rust toolchain
(https://rustup.rs) and a C++ compiler installed:

    cd editor/egui
    cargo build --release

builds the editor as `editor/egui/target/release/sidbase`. rustup installs the version of Rust that
`rust-toolchain.toml` names on the first build.

- Linux: also the ALSA development package -- on Debian and Ubuntu,
  `build-essential pkg-config libasound2-dev`.
- Windows: the Microsoft C++ build tools, which the Rust installer offers to set up, and LLVM
  (https://llvm.org/), whose libclang the build uses for audio interfaces' own drivers: set
  `LIBCLANG_PATH` to the folder holding `libclang.dll` if LLVM is not where its installer puts
  it. The first build downloads Steinberg's SDK for those drivers, unless `CPAL_ASIO_DIR` names
  a copy of it.
- macOS: the Xcode command line tools (`xcode-select --install`).

## What is where

- `editor/sidcore` -- the engine: the song model, the packer that turns a song into the
  player's data, the 6502 emulator and assembler the editor plays songs on, the importers, and
  the glue to reSIDfp.
- `editor/egui` -- the editor itself, built with egui.
- `egui-daw` -- the widget kit the editor is built with: the clip timeline, the piano roll,
  knobs, scopes and the theme. It is MIT-licensed, so other projects can use it on their own.
- `player/c2/player3.s` -- the player, in 6502 assembly for the c2 assembler
  (https://github.com/Hammarberg/c2). `player3.flat.s` is generated from it by
  `tools/preexpand.py`, and is what the editor assembles for every song.
- `editor/csrc/residfp` -- reSIDfp, the SID emulation; `editor/vendor/egui-winit` -- egui's
  window glue, with a few local changes marked in its source.

## Credits

SIDbase by Kenneth 'Slaygon' Mutka.

With great inspiration from GoatTracker 2 by Lasse 'Cadaver' Öörni, SID Factory II and in
particular Driver 11.x by Thomas Egeskov Petersen (Laxity), SID-Wizard by Mihály 'Hermit'
Horváth, and DMC by Brian of Graffity.

Scenior advisor: Tomas Danko.

Testing and ideas: Valerie 'LMania' Klein, Sebastian 'Moog' Bachliński.

The spark plug: John 'CRT' Hammarberg.

Jump starters: Markus 'Makke' Lagré, Leon 'LPChip' Moorrees.

Logo: TALENT of Censor Design.

Cheerleader: Erika 'ziona' Wittmann.

SIDbase uses reSIDfp by Antti S. Lankila and Leandro Nini, based on reSID by Dag Lem.

## Changes

Changes in 0.7.0:

- New CMD available; NST (note start) - It allows you to toggle hard restart and re-attack of the instrument on/off, as well as leaving pulse/filter walkers running on new notes
- SID-Wizard imports are now much more accurate. They also use the new NST command where possible. SIDbase also got a new SID-Wizard Origin
- GoatTracker 2 and SidFactory II imports are now more accurate as well
- Improved seek accuracy in the editor (and export to .sid where locators do not start at 0)
- The automation lane view in the Clip Editor can now be resized with a toggle
- File>Revert to Latest Save will load the latest version on disk of a project
- By popular demand, you also got a File>Quit menu option :)
- Weird maximum size pattern no longer weird
- New instruments now set the test bit ($09)
- When stopping a song, it actually stops entirely now - No more leaking arps, most notably on 6581
- You can now use the recording markers as playback loop points. Use Shift-F3 to play that region
- You can now set the loop markers in the Clip Editor as well
- USBSID-Pico support (multi-SID support will arrive in 0.8.0)

Changes in 0.6.6:

- Errors in the documentation with regard to SID write order, specifically in SID-Wizard fixed (Thanks Hermit!)
- SIDbase will now start even when there is no hardware render path available on Linux
- Start-up messages now attempt to guide you when SIDbase does not start
- Binary files are now stripped of symbols, making them smaller (lin: 46>30MB, win: 31>28, mac: 60>42)
- There are now a few new fields in the .sid JSON manifest to calculate beats for a song: clock: { beat_ticks, beats_per_bar, counter }, where counter points to an address
- A crash occurred sometimes when a new image was created for playback - This is now hopefully fixed
- BND lines sometimes ran away uncontrolled. They no longer should.
- Exception code: 0xc0000005, offset 0x00000000013bdd27 crash on certain ASIO configurations fixed
- Windows: SIDbase now loads only the interface driver you pick, and Windows audio plays whenever that one can't

Changes in 0.6.5:

- .sid exports now set the correct freepages flags
- Generated frequency table is now generated in-place instead of outside the music blob
- BND lines did not work properly on some instruments - This is now fixed

## License

Copyright (C) 2026 Kenneth Mutka.

SIDbase is free software: you can redistribute it and/or modify it under the terms of the GNU
General Public License as published by the Free Software Foundation, either version 2 of the
License, or (at your option) any later version. It comes with ABSOLUTELY NO WARRANTY; see
`COPYING` for the details.

A `.sid` file exported from SIDbase contains a copy of SIDbase's player in binary form. As a
special exception, the copyright holder gives you permission to use, copy, change and distribute
that copy without restriction and without giving credit, on its own or as part of any project,
commercial or not. The exception does not cover the player's source code, which is under the GNU
General Public License like the rest of SIDbase.

The songs in `songs/` are music, not source code, and are not under the GNU General Public License.
They are copyright (C) Kenneth 'Slaygon' Mutka. You may use them in free, non-commercial projects.
Using them in a commercial product requires the author's permission.

The components SIDbase builds on keep their own licenses, collected in
`THIRD-PARTY-LICENSES.txt`. egui-daw is under the MIT License (`egui-daw/LICENSE`). A Windows
build also contains Steinberg's SDK for audio interface drivers, which it uses under version 3
of the GNU General Public License, so a Windows build as a whole is under version 3.

## The license in plain words

This is a summary of the license above. Where the two differ, the license is what counts.

### SIDbase and its source code

You can:

- Use SIDbase for anything, commercial work included, at no cost.
- Read the source code, learn from it and change it. You don't have to publish changes you only
  use yourself.
- Pass SIDbase on, changed or not, for free or for money.
- Build something of your own from the source code.

If you pass on SIDbase, or something built from its source code, you have to:

- Keep it under the same license, so that whoever gets it from you can do all of this too.
- Make the complete source code available to them, your changes included.
- Keep the copyright notices and the license files with it.
- Note in the files you've changed that you changed them, and when.

You can't:

- Use SIDbase's source code in a closed-source program that you pass on.
- Add restrictions of your own, such as "not for commercial use".
- Hold the authors responsible if something goes wrong. There's no warranty.

The widget kit, `egui-daw`, has simpler rules: you can use it in any program, closed-source ones
included, as long as its copyright notice and license text go with it.

### The songs in `songs/`

They are Slaygon's music, not source code, and SIDbase's license doesn't cover them. Open them in
SIDbase to hear them and see how they are made. You can use them in a free, non-commercial project,
such as a demo, but ask the author before you use one in a commercial product.

The songs on the home page belong to their composers. Ask the composer before you use one of those
in a commercial product.

### The files you export

The songs you make in SIDbase are yours. You can release or sell the files you export, and use them
in any project, commercial or not: a demo, a game, a video, an album. You don't have to ask, pay or
give credit.

- **MIDI, WAV and FLAC** files contain your music and nothing of SIDbase.
- **`.sid`** files also contain SIDbase's player, in binary form. The exception above covers it, so
  you can use a `.sid` just as freely.

You can't:

- Do the same with the player's source code. If your project includes it, the rules for the source
  code apply.
- Publish somebody else's music without asking them. A song you import, cover or get from another
  composer is still theirs, whatever you export it as.
