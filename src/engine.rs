//! Search-side wrapper: the shim's Stockfish engine handle, NNUE network
//! extraction, and limit mapping.
//!
//! One `SearchBackend` owns one Stockfish `Engine`. Searches are blocking;
//! the FFI layer serialises access with a mutex (mirroring the engine this
//! replaces). `stop` may be called from another thread while a search runs.

use std::ffi::{c_char, c_int, c_void, CString};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Raw shim bindings (search side)
// ---------------------------------------------------------------------------

/// Mirrors the shim's `SFSearchResult`.
#[repr(C)]
struct SfSearchResult {
    bestmove: [c_char; 8],
    score_cp: c_int,
    mate_in: c_int,
    depth: c_int,
    nodes: u64,
    time_ms: u64,
}

/// Mirrors the shim's `SFLimits`.
#[repr(C)]
struct SfLimits {
    movetime_ms: u64,
    depth: c_int,
    nodes: u64,
}

extern "C" {
    fn sf_create(net_file: *const c_char, hash_mb: c_int, threads: c_int) -> *mut c_void;
    fn sf_destroy(engine: *mut c_void);
    fn sf_search_limits(
        engine: *mut c_void,
        fen: *const c_char,
        limits: SfLimits,
    ) -> SfSearchResult;
    fn sf_stop(engine: *mut c_void);
    fn sf_set_threads(engine: *mut c_void, threads: c_int);
    fn sf_set_hash(engine: *mut c_void, megabytes: c_int);
}

// ---------------------------------------------------------------------------
// NNUE network: embedded at compile time, extracted once per install
// ---------------------------------------------------------------------------

/// The embedded Stockfish network. Extracted to the temp directory on first
/// use because Stockfish loads nets from files (and memory-maps a shared
/// replica). The temp file is named by content length, so a changed network
/// (almost always a changed size) re-extracts automatically.
fn net_path() -> Option<&'static PathBuf> {
    static NET: OnceLock<Option<PathBuf>> = OnceLock::new();
    NET.get_or_init(|| {
        let bytes: &[u8] = include_bytes!(env!("NETWORK_PATH"));
        let dest = std::env::temp_dir()
            .join(format!("chess-analyzer-engine-sf19-{}.nnue", bytes.len()));
        match fs::metadata(&dest) {
            Ok(md) if md.len() == bytes.len() as u64 => Some(dest),
            _ => {
                fs::write(&dest, bytes).ok()?;
                Some(dest)
            }
        }
    })
    .as_ref()
}

// ---------------------------------------------------------------------------
// Safe wrapper
// ---------------------------------------------------------------------------

/// A completed search's outcome (side-to-move perspective).
#[derive(Debug, Clone)]
pub struct SearchOutcome {
    /// Best move in UCI notation; empty when there is no legal move.
    pub best_uci: String,
    /// Centipawns from the side to move's perspective (Stockfish scale).
    pub score_cp: i32,
    /// Signed mate distance in moves: > 0 = side to move mates in N,
    /// < 0 = side to move is mated in N, 0 = no forced mate.
    pub mate_in: i32,
    /// Last completed depth, in plies.
    pub depth: i32,
    /// Total nodes searched.
    pub nodes: u64,
    /// Wall-clock search duration, milliseconds.
    pub time_ms: u64,
}

/// A Stockfish engine handle. Not `Sync`: one search at a time per handle;
/// callers serialise with a mutex (the FFI `ChessEngine` does).
pub struct SearchBackend {
    handle: *mut c_void,
}

// The shim serialises its own result state with a mutex; the handle is only
// ever dereferenced through &self, and searches are serialised by the owner.
unsafe impl Send for SearchBackend {}

impl SearchBackend {
    /// Create an engine. `hash_mb`/`threads` of 0 use Stockfish defaults;
    /// the FFI layer resizes both right after construction. Returns None if
    /// the network cannot be located or Stockfish fails to initialize.
    pub fn new(hash_mb: i32, threads: i32) -> Option<SearchBackend> {
        let net = net_path()?;
        let net_c = CString::new(net.as_os_str().as_encoded_bytes()).ok()?;
        let handle =
            unsafe { sf_create(net_c.as_ptr(), hash_mb.max(0), threads.max(0)) };
        if handle.is_null() {
            return None;
        }
        Some(SearchBackend { handle })
    }

    /// Blocking search of `fen` with the given limits (0 = unlimited per
    /// field). Returns None only on bad arguments; a search that finds
    /// nothing reports an empty `best_uci`.
    pub fn search(&self, fen: &str, movetime_ms: u64, depth: i32, nodes: u64) -> Option<SearchOutcome> {
        let fen_c = CString::new(fen.as_bytes()).ok()?;
        let limits = SfLimits {
            movetime_ms,
            depth,
            nodes,
        };
        let out = unsafe { sf_search_limits(self.handle, fen_c.as_ptr(), limits) };
        let mut best = [0u8; 8];
        for (dst, src) in best.iter_mut().zip(out.bestmove.iter()) {
            *dst = *src as u8;
        }
        let best_uci = String::from_utf8_lossy(&best)
            .trim_end_matches('\0')
            .to_string();
        Some(SearchOutcome {
            best_uci,
            score_cp: out.score_cp,
            mate_in: out.mate_in,
            depth: out.depth,
            nodes: out.nodes,
            time_ms: out.time_ms,
        })
    }

    /// The raw engine handle, for lock-free `stop` from another thread.
    pub fn as_raw(&self) -> *mut c_void {
        self.handle
    }

    /// Set the search thread count (takes effect on the next search).
    pub fn set_threads(&self, threads: u32) {
        unsafe { sf_set_threads(self.handle, threads as c_int) };
    }

    /// Resize the transposition table in megabytes (clears it).
    pub fn set_hash(&self, megabytes: u32) {
        if megabytes > 0 {
            unsafe { sf_set_hash(self.handle, megabytes as c_int) };
        }
    }
}

/// Lock-free stop for a raw handle (see [`SearchBackend::as_raw`]).
///
/// # Safety
///
/// `handle` must be a live engine handle. `sf_stop` only sets Stockfish's
/// stop flag, and `go()` clears the flag at the start of every search, so a
/// stop between searches is harmless.
pub unsafe fn stop_raw(handle: *mut c_void) {
    if !handle.is_null() {
        sf_stop(handle);
    }
}

impl Drop for SearchBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { sf_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}