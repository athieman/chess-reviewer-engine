//! Links the Stockfish C shim static library and locates the NNUE network.
//!
//! The shim (shim/sf_shim.{h,cpp}, vendored into this repo) is built by
//! shim/build.sh against a Stockfish source checkout; Stockfish's own
//! Makefile is desktop-only, so build.sh compiles its sources directly.
//!
//! SF_SHIM_LIB points at the prebuilt static lib for the host triple, e.g.
//!   SF_SHIM_LIB=shim/build/libsf_host_arm64.a
//! iOS/xcframework packaging supplies its own slice via the same knob.
//!
//! SF_NET (or the first nn-*.nnue under $SF_SRC/src) points at the NNUE
//! network, which is embedded into the library at compile time — the app
//! creates engines with no arguments, exactly like the engine it replaces.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=SF_SHIM_LIB");
    println!("cargo:rerun-if-env-changed=SF_SRC");
    println!("cargo:rerun-if-env-changed=SF_NET");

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

    // Relink when the shim library or its sources change — without this,
    // cargo happily links a stale .a after shim/build.sh reruns (observed:
    // a shim fix appeared to "not work" because the test binary was never
    // relinked).
    println!("cargo:rerun-if-changed={}", lib_path.display());
    println!("cargo:rerun-if-changed=shim/sf_shim.cpp");
    println!("cargo:rerun-if-changed=shim/sf_shim.h");

    // The shim and Stockfish are C++; link the C++ runtime and threading lib.
    println!("cargo:rustc-link-lib=c++");
    match env::var("CARGO_CFG_TARGET_OS").unwrap_or_default().as_str() {
        "macos" | "ios" | "linux" => println!("cargo:rustc-link-lib=pthread"),
        _ => {}
    }

    // NNUE network: embedded via include_bytes!(env!("NETWORK_PATH")) in
    // src/engine.rs and extracted to a temp file on first engine creation.
    let sf_src = env::var("SF_SRC")
        .unwrap_or_else(|_| format!("{}/../../stockfish-19", manifest));
    let net: PathBuf = match env::var("SF_NET") {
        Ok(p) => PathBuf::from(p),
        Err(_) => {
            let src_dir = Path::new(&sf_src).join("src");
            let mut nets: Vec<PathBuf> = fs::read_dir(&src_dir)
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .filter(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| {
                                    n.starts_with("nn-") && n.ends_with(".nnue")
                                })
                        })
                        .collect()
                })
                .unwrap_or_default();
            nets.sort();
            nets.into_iter().next().unwrap_or_else(|| {
                panic!(
                    "No NNUE network (nn-*.nnue) found under {}/src — \
                     run the Stockfish tree's scripts/net.sh, or set SF_NET.",
                    sf_src
                )
            })
        }
    };
    if !net.exists() {
        panic!("NNUE network not found: {}", net.display());
    }
    println!("cargo:rustc-env=NETWORK_PATH={}", net.display());
    println!("cargo:rerun-if-changed={}", net.display());
}