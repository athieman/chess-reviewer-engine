//! Build configuration: locates the NNUE network (embedded at compile time)
//! and the Stockfish shim dylib directory (loaded at runtime by
//! src/shim_api.rs — Stockfish is never statically linked).
//!
//! - `SF_NET` (or the first `nn-*.nnue` under `$SF_SRC/src`, default
//!   `../../stockfish-19`) points at the NNUE network.
//! - `SF_DYLIB_DIR` (default `shim/build`) points at the directory holding
//!   `libstockfish_dp.dylib` / `libstockfish_base.dylib`, built by
//!   `shim/build_dylibs.sh` from a Stockfish source checkout.
//!
//! At runtime, `CAE_SF_DYLIB_DIR` overrides the dylib directory (the iOS app
//! points it at its bundle's framework directory).
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=SF_SRC");
    println!("cargo:rerun-if-env-changed=SF_NET");
    println!("cargo:rerun-if-env-changed=SF_DYLIB_DIR");

    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");

    // --- Shim dylib directory (runtime dlopen target) ---
    let dylib_dir = env::var("SF_DYLIB_DIR")
        .unwrap_or_else(|_| format!("{}/shim/build", manifest));
    let base_dylib = Path::new(&dylib_dir).join("libstockfish_base.dylib");
    if !base_dylib.exists() {
        panic!(
            "Stockfish shim dylib not found: {}\n\
             Run shim/build_dylibs.sh (needs a Stockfish source tree; set \
             SF_SRC if it is not at the default location), or set \
             SF_DYLIB_DIR to the directory holding the dylibs.",
            base_dylib.display()
        );
    }
    println!("cargo:rustc-env=SF_DYLIB_DIR={}", dylib_dir);
    println!("cargo:rerun-if-changed={}", base_dylib.display());
    println!(
        "cargo:rerun-if-changed={}",
        Path::new(&dylib_dir).join("libstockfish_dp.dylib").display()
    );

    // --- NNUE network: embedded via include_bytes!(env!("NETWORK_PATH")) in
    // src/engine.rs and extracted to a temp file on first engine creation.
    let sf_src =
        env::var("SF_SRC").unwrap_or_else(|_| format!("{}/../../stockfish-19", manifest));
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

    // Stockfish loads its net by EvalFileDefaultName — the file name baked
    // into the engine at build time — from the directory containing the path
    // handed to sf_create. The runtime extraction must therefore reproduce
    // that exact file name; emit it so the extractor can.
    let net_name = net
        .file_name()
        .and_then(|n| n.to_str())
        .expect("net file name is utf-8");
    println!("cargo:rustc-env=NNUE_FILE_NAME={}", net_name);
}