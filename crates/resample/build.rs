//! Builds the vendored libsoxr 0.1.3 (LGPL-2.1) with the plain-C engines,
//! including the double-precision `cr64` engine used for VHQ.

fn main() {
    let dir = std::path::Path::new("libsoxr");
    let sources = [
        "soxr.c",
        "data-io.c",
        "dbesi0.c",
        "filter.c",
        "cr.c",
        "cr32.c",
        "cr64.c",
        "fft4g.c",
        "fft4g32.c",
        "fft4g64.c",
        "vr32.c",
    ];
    let mut b = cc::Build::new();
    b.include(dir).define("SOXR_LIB", "0").warnings(false);
    if b.get_compiler().is_like_msvc() {
        b.define("_USE_MATH_DEFINES", None);
    } else {
        b.flag_if_supported("-std=gnu99");
    }
    for s in sources {
        b.file(dir.join(s));
    }
    b.compile("soxr");
    println!("cargo:rerun-if-changed=libsoxr");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os != "windows" {
        println!("cargo:rustc-link-lib=m");
    }
}
