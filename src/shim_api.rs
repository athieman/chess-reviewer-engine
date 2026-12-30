//! Runtime dispatch to the Stockfish shim dylib.
//!
//! Stockfish is never statically linked: at first use this module `dlopen`s
//! the variant matching the CPU — the dotprod build (`libstockfish_dp.dylib`,
//! for A13+ Apple silicon where INT8 NNUE inference is meaningfully faster)
//! when `dotprod` is detected, else the baseline NEON build — and resolves
//! every shim entry point through the function table below. A missing dotprod
//! dylib falls back to base, so a partial bundle still runs.
//!
//! Dylib search order:
//!   1. `$CAE_SF_DYLIB_DIR` (runtime override; the app points this at its
//!      bundle's framework directory),
//!   2. the directory baked in at compile time (`SF_DYLIB_DIR`, set by
//!      build.rs — the dev tree's `shim/build`).

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

/// Mirrors the shim's `SFSearchResult`.
#[repr(C)]
pub struct SfSearchResult {
    pub bestmove: [c_char; 8],
    pub score_cp: c_int,
    pub mate_in: c_int,
    pub depth: c_int,
    pub nodes: u64,
    pub time_ms: u64,
}

/// Mirrors the shim's `SFLimits`.
#[repr(C)]
pub struct SfLimits {
    pub movetime_ms: u64,
    pub depth: c_int,
    pub nodes: u64,
}

/// Every shim entry point the crate uses.
pub struct ShimApi {
    // Board API
    pub board_create: extern "C" fn() -> *mut c_void,
    pub board_set_fen: extern "C" fn(*mut c_void, *const c_char) -> c_int,
    pub board_destroy: extern "C" fn(*mut c_void),
    pub board_fen: extern "C" fn(*mut c_void, *mut c_char, c_int) -> c_int,
    pub board_side: extern "C" fn(*mut c_void) -> c_int,
    pub board_piece: extern "C" fn(*mut c_void, c_int) -> c_int,
    pub board_ep_square: extern "C" fn(*mut c_void) -> c_int,
    pub board_legal_moves: extern "C" fn(*mut c_void, *mut [c_char; 8], c_int) -> c_int,
    pub board_is_legal: extern "C" fn(*mut c_void, *const c_char) -> c_int,
    pub board_make: extern "C" fn(*mut c_void, *const c_char) -> c_int,
    pub board_undo: extern "C" fn(*mut c_void) -> c_int,
    pub board_attackers: extern "C" fn(*mut c_void, c_int, c_int, *mut c_int, c_int) -> c_int,
    pub board_status: extern "C" fn(*mut c_void) -> c_int,
    pub board_king_square: extern "C" fn(*mut c_void, c_int) -> c_int,
    pub board_pawn_attacks: extern "C" fn(*mut c_void, c_int) -> u64,
    pub board_attacks_from: extern "C" fn(*mut c_void, c_int, c_int) -> u64,
    pub board_see_ge: extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int,
    // Search API
    pub create: extern "C" fn(*const c_char, c_int, c_int) -> *mut c_void,
    pub destroy: extern "C" fn(*mut c_void),
    pub search_limits: extern "C" fn(*mut c_void, *const c_char, SfLimits) -> SfSearchResult,
    pub search_moves: extern "C" fn(
        *mut c_void,
        *const c_char,
        SfLimits,
        *const *const c_char,
        c_int,
    ) -> SfSearchResult,
    pub stop: extern "C" fn(*mut c_void),
    pub set_threads: extern "C" fn(*mut c_void, c_int),
    pub set_hash: extern "C" fn(*mut c_void, c_int),
}

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// RTLD_NOW on macOS/iOS/Linux.
const RTLD_NOW: c_int = 0x2;

static API: OnceLock<ShimApi> = OnceLock::new();

/// The resolved shim, loading it on first use.
pub fn api() -> &'static ShimApi {
    API.get_or_init(load)
}

/// Pick the dylib name for this CPU.
fn variant_name() -> &'static str {
    #[cfg(all(
        target_arch = "aarch64",
        any(target_os = "ios", target_os = "macos", target_os = "linux")
    ))]
    {
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            return "dp";
        }
    }
    "base"
}

/// Shared library extension for this platform.
#[cfg(target_os = "android")]
const DYLIB_EXT: &str = ".so";
#[cfg(not(target_os = "android"))]
const DYLIB_EXT: &str = ".dylib";

/// Candidate dylib references, in preference order (macOS/iOS):
///   1. `$CAE_SF_DYLIB_DIR/{name}` — explicit override;
///   2. `@executable_path/Frameworks/Stockfish{V}.framework/Stockfish{V}` —
///      the App Store shape: ASC rejects bundles whose Frameworks/ holds
///      loose dylibs (ITMS-90426 and friends), so the app wraps each
///      dylib in a framework;
///   3. `@rpath/{name}` — dev/simulator bundles: loose dylibs in
///      Frameworks/, resolved through Xcode's rpath (install names are
///      @rpath-qualified);
///   4. `{SF_DYLIB_DIR}/{name}` — the dev tree path baked in at compile time.
///
/// On Android the Apple-specific shapes (@executable_path, @rpath,
/// framework wrapping) do not exist; candidates are the override dir and
/// the compile-time dir only:
///   1. `$CAE_SF_DYLIB_DIR/{name}` — the app points this at the directory
///      it extracted its bundled `libstockfish_*.so` files into;
///   2. `{SF_DYLIB_DIR}/{name}` — the dev tree path baked in at compile time.
fn dylib_candidates() -> Vec<String> {
    let variant = variant_name();
    let mut names = vec![format!("libstockfish_{variant}{DYLIB_EXT}")];
    if variant != "base" {
        names.push(format!("libstockfish_base{DYLIB_EXT}"));
    }
    let mut out = Vec::new();
    if let Ok(dir) = std::env::var("CAE_SF_DYLIB_DIR") {
        for name in &names {
            out.push(std::path::Path::new(&dir).join(name).display().to_string());
        }
    }
    // Framework-wrapped copies first (the App Store bundle shape), then the
    // loose @rpath names (development builds). Apple-only bundle shapes.
    #[cfg(not(target_os = "android"))]
    {
        for name in &names {
            let framework = framework_name(name);
            out.push(format!("@executable_path/Frameworks/{framework}.framework/{framework}"));
        }
        for name in &names {
            out.push(format!("@rpath/{name}"));
        }
    }
    for name in &names {
        out.push(std::path::Path::new(env!("SF_DYLIB_DIR"))
            .join(name)
            .display()
            .to_string());
    }
    out
}

/// `libstockfish_dp.dylib` -> `StockfishDP`: the framework name the app
/// bundle wraps each dylib in for App Store distribution.
#[cfg(not(target_os = "android"))]
fn framework_name(dylib: &str) -> String {
    let stem = dylib.trim_start_matches("libstockfish_").trim_end_matches(".dylib");
    let mut out = String::from("Stockfish");
    for mut c in stem.chars() {
        if c == '_' { c = '-'; }
        out.push(c.to_ascii_uppercase());
    }
    out
}

fn load() -> ShimApi {
    let mut tried: Vec<String> = Vec::new();
    for path in dylib_candidates() {
        tried.push(path.clone());
        let c_path = CString::new(path.as_bytes()).expect("dylib path has no interior NUL");
        // SAFETY: dlopen with a NUL-terminated path; RTLD_NOW resolves
        // all symbols eagerly so dlsym below cannot fail lazily.
        let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if !handle.is_null() {
            return unsafe { build_api(handle) };
        }
    }
    panic!(
        "Stockfish shim dylib not found (tried: {}).\n\
         Run shim/build_dylibs.sh, or set CAE_SF_DYLIB_DIR to the directory \
         holding libstockfish_dp.dylib / libstockfish_base.dylib.",
        tried.join(", ")
    );
}

/// Resolve every symbol from an open dylib handle, panicking on the first
/// missing one (a mismatched dylib build must fail loudly, not silently).
unsafe fn build_api(handle: *mut c_void) -> ShimApi {
    macro_rules! sym {
        ($name:literal) => {{
            let c_name = CString::new($name).unwrap();
            let ptr = dlsym(handle, c_name.as_ptr());
            if ptr.is_null() {
                panic!("shim dylib is missing symbol {}", $name);
            }
            std::mem::transmute::<*mut c_void, _>(ptr)
        }};
    }
    ShimApi {
        board_create: sym!("sf_board_create"),
        board_set_fen: sym!("sf_board_set_fen"),
        board_destroy: sym!("sf_board_destroy"),
        board_fen: sym!("sf_board_fen"),
        board_side: sym!("sf_board_side"),
        board_piece: sym!("sf_board_piece"),
        board_ep_square: sym!("sf_board_ep_square"),
        board_legal_moves: sym!("sf_board_legal_moves"),
        board_is_legal: sym!("sf_board_is_legal"),
        board_make: sym!("sf_board_make"),
        board_undo: sym!("sf_board_undo"),
        board_attackers: sym!("sf_board_attackers"),
        board_status: sym!("sf_board_status"),
        board_king_square: sym!("sf_board_king_square"),
        board_pawn_attacks: sym!("sf_board_pawn_attacks"),
        board_attacks_from: sym!("sf_board_attacks_from"),
        board_see_ge: sym!("sf_board_see_ge"),
        create: sym!("sf_create"),
        destroy: sym!("sf_destroy"),
        search_limits: sym!("sf_search_limits"),
        search_moves: sym!("sf_search_moves"),
        stop: sym!("sf_stop"),
        set_threads: sym!("sf_set_threads"),
        set_hash: sym!("sf_set_hash"),
    }
}