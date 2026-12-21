// Rust FFI spike: drive the Stockfish shim from Rust and verify it returns
// the correct opening move. This is the boundary the analysis pipeline will
// use; for (b) the same calls go through a runtime-selected dylib handle.
use std::ffi::{c_char, c_int, c_void, CString};
use std::os::raw::c_void as RawCVoid;

#[repr(C)]
#[derive(Clone, Copy)]
struct SfSearchResult {
    bestmove: [c_char; 8],
    score_cp: c_int,
    mate_in: c_int,
    depth: c_int,
}

extern "C" {
    fn sf_create(net_file: *const c_char, hash_mb: c_int, threads: c_int) -> *mut RawCVoid;
    fn sf_destroy(engine: *mut RawCVoid);
    fn sf_set_position(engine: *mut RawCVoid, fen: *const c_char) -> c_int;
    fn sf_search(engine: *mut RawCVoid, fen: *const c_char, movetime_ms: u64) -> SfSearchResult;
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("interior nul")
}

fn bestmove_str(r: &SfSearchResult) -> String {
    r.bestmove
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8 as char)
        .collect()
}

fn main() {
    let net = std::env::args().nth(1).expect("usage: sf_ffi_test <net_file>");
    unsafe {
        let engine = sf_create(cstr(&net).as_ptr(), 0, 0);
        assert!(!engine.is_null(), "sf_create failed (net load?)");

        let start = cstr("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");
        let r = sf_search(engine, start.as_ptr(), 300);
        println!(
            "startpos: bestmove={} score_cp={} mate_in={} depth={}",
            bestmove_str(&r), r.score_cp, r.mate_in, r.depth
        );

        let mate = cstr("6k1/5ppp/8/8/8/8/8/R6K w - - 0 1");
        let m = sf_search(engine, mate.as_ptr(), 300);
        println!(
            "mate-in-1: bestmove={} score_cp={} mate_in={} depth={}",
            bestmove_str(&m), m.score_cp, m.mate_in, m.depth
        );

        sf_destroy(engine);
        let ok = bestmove_str(&r) == "e2e4" && bestmove_str(&m) == "a1a8" && m.mate_in == 1;
        println!("{}", if ok { "PASS" } else { "FAIL" });
        std::process::exit(if ok { 0 } else { 1 });
    }
}
