// Compile reSIDfp. The preview engine is the packed player3 image, assembled in process by
// asm6502 and run inside cpu6502 (src/edpack3.rs), so this crate contains no C player at all:
// the editor plays the one player it exports.
fn main() {
    let csrc = "../csrc";

    // reSIDfp engine (libresidfp 1.3.0, vendored under ../csrc/residfp/) + the C ABI shim.
    // Separate C++ build, with no configure step: csrc/residfp/siddefs-fp.h stands in for the
    // header configure makes.
    let residfp_dir = format!("{csrc}/residfp");
    let mut cpp = cc::Build::new();
    cpp.cpp(true)
        .std("c++17") // /std:c++17 on MSVC, -std=c++17 on gcc/clang; std::clamp needs it
        .include(csrc) // shim's "residfp/SID.h"
        .include(&residfp_dir) // resample/*.cpp reach "siddefs-fp.h", SID.h "residfp/residfp_defs.h"
        .file(format!("{csrc}/residfp_shim.cpp"))
        .file(format!("{residfp_dir}/resample/SincResampler.cpp"))
        .file(format!("{residfp_dir}/version.cc"));
    for f in [
        "Dac.cpp", "EnvelopeGenerator.cpp", "ExternalFilter.cpp", "Filter.cpp",
        "Filter6581.cpp", "Filter8580.cpp", "FilterModelConfig.cpp",
        "FilterModelConfig6581.cpp", "FilterModelConfig8580.cpp",
        "Integrator6581.cpp", "Integrator8580.cpp", "OpAmp.cpp", "SID.cpp",
        "Spline.cpp", "WaveformCalculator.cpp", "WaveformGenerator.cpp",
    ] {
        cpp.file(format!("{residfp_dir}/{f}"));
    }
    // MSVC reports __cplusplus as 199711 unless told otherwise, and siddefs-fp.h takes the
    // language level from it.
    if cpp.get_compiler().is_like_msvc() {
        cpp.flag("/Zc:__cplusplus");
    }
    cpp.warnings(false).compile("residfp");

    println!("cargo:rerun-if-changed={csrc}/residfp_shim.cpp");
    println!("cargo:rerun-if-changed={residfp_dir}");
}
