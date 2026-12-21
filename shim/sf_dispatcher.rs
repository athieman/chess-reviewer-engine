// (b) runtime dotprod dispatch: detect the CPU's dotprod support and dlopen
// the matching Stockfish dylib, then drive it through the shim's C API via
// function pointers. Same code path the analysis pipeline will use.
use std::ffi::{c_char, c_int, c_void, CString};
use std::mem::transmute;

#[repr(C)]
#[derive(Clone, Copy)]
struct SfSearchResult {
    bestmove: [c_char; 8],
    score_cp: c_int,
    mate_in: c_int,
    depth: c_int,
}

type SfCreate = unsafe extern "C" fn(*const c_char, c_int, c_int) -> *mut c_void;
type SfSearch = unsafe extern "C" fn(*mut c_void, *const c_char, u64) -> SfSearchResult;
type SfDestroy = unsafe extern "C" fn(*mut c_void);

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 0x2;
const RTLD_LOCAL: c_int = 0x4;

fn bestmove_str(r: &SfSearchResult) -> String {
    r.bestmove.iter().take_while(|&&c| c != 0).map(|&c| c as u8 as char).collect()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: sf_dispatcher <dylib_dir> <net_file>");
    let net = args.next().expect("net file");

    let use_dp = std::arch::is_aarch64_feature_detected!("dotprod");
    let name = if use_dp { "libstockfish_dp.dylib" } else { "libstockfish_base.dylib" };
    println!("dotprod_detected={} -> {}", use_dp, name);

    unsafe {
        let path = CString::new(format!("{}/{}", dir, name)).unwrap();
        let handle = dlopen(path.as_ptr(), RTLD_NOW | RTLD_LOCAL);
        assert!(!handle.is_null(), "dlopen({}) failed", name);

        let s_create = CString::new("sf_create").unwrap();
        let s_search = CString::new("sf_search").unwrap();
        let s_destroy = CString::new("sf_destroy").unwrap();
        let create: SfCreate = transmute(dlsym(handle, s_create.as_ptr()));
        let search: SfSearch = transmute(dlsym(handle, s_search.as_ptr()));
        let destroy: SfDestroy = transmute(dlsym(handle, s_destroy.as_ptr()));

        let net_c = CString::new(net).unwrap();
        let engine = create(net_c.as_ptr(), 0, 0);
        assert!(!engine.is_null(), "sf_create failed");

        let start = CString::new("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").unwrap();
        let r = search(engine, start.as_ptr(), 300);
        println!("startpos: bestmove={} score_cp={} depth={}", bestmove_str(&r), r.score_cp, r.depth);

        let mate = CString::new("6k1/5ppp/8/8/8/8/8/R6K w - - 0 1").unwrap();
        let m = search(engine, mate.as_ptr(), 300);
        println!("mate-in-1: bestmove={} mate_in={}", bestmove_str(&m), m.mate_in);

        destroy(engine);
        let ok = bestmove_str(&r) == "e2e4" && bestmove_str(&m) == "a1a8" && m.mate_in == 1;
        println!("{}", if ok { "PASS" } else { "FAIL" });
        std::process::exit(if ok { 0 } else { 1 });
    }
}
