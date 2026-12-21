// Links the Stockfish C shim static library.
//
// The shim (shim/sf_shim.{h,cpp}, vendored into this repo) is built by
// shim/build.sh against a Stockfish source checkout; Stockfish's own
// Makefile is desktop-only, so build.sh compiles its sources directly.
//
// SF_SHIM_LIB points at the prebuilt static lib for the host triple, e.g.
//   SF_SHIM_LIB=~/Developer/stockfish-19/shim/build/libsf_host_arm64.a
// iOS/xcframework packaging (P6) supplies its own slice via the same knob.
use std::env;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=SF_SHIM_LIB");

    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let default_lib = format!("{}/shim/build/libsf_host_arm64.a", manifest);
    let lib = env::var("SF_SHIM_LIB").unwrap_or(default_lib);
    let lib_path = Path::new(&lib);

    if !lib_path.exists() {
        panic!(
            "Stockfish shim library not found: {}\n\
             Build it with shim/build.sh (needs a Stockfish source tree), \
             or set SF_SHIM_LIB to the .a path.",
            lib
        );
    }

    // libsf_host_arm64.a -> link-search the directory, link static=sf_host_arm64
    let dir = lib_path.parent().expect("lib path has a parent");
    let file = lib_path.file_stem().and_then(|s| s.to_str()).expect("utf-8 file name");
    let link_name = file.strip_prefix("lib").unwrap_or(file);

    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static={}", link_name);

    // The shim and Stockfish are C++; link the C++ runtime and threading lib.
    println!("cargo:rustc-link-lib=c++");
    match env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str() {
        "macos" | "ios" | "linux" => println!("cargo:rustc-link-lib=pthread"),
        _ => {}
    }
}