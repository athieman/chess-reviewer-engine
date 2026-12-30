//! UniFFI bindings for embedding the engine in native applications,
//! primarily the Chess Analyzer iOS app. The Swift bindings are generated
//! from this module with the bindgen tool:
//!
//! ```sh
//! cargo build --release --lib
//! cargo run --features bindgen-tool --bin chess-analyzer-uniffi-bindgen -- \
//!     generate --library target/release/libchess_analyzer_engine.dylib \
//!     --language swift --out-dir target/swift
//! ```
//!
//! The API is intentionally small and synchronous:
//!
//! - One [`ChessEngine`] per game/analysis context.
//! - Positions are set with a FEN string ([`ChessEngine::set_fen`]) and advanced with
//!   [`ChessEngine::make_move`].
//! - Analysis runs on the calling thread via [`ChessEngine::analyze`] and returns the result.
//!   [`ChessEngine::stop`] may be called from another thread to abort early.
//!
//! Scores are always in centipawns **from the side-to-move's perspective** (UCI convention).
//! Use the result's `mate` field (positive = side to move mates in N, negative = gets mated in
//! N, 0 = no forced mate) for mate detection; `score` is meaningless when `mate != 0`.
//!
//! [`ChessEngine`] is safe to share across threads: the engine state is behind a mutex, so
//! concurrent calls are serialised (a running `analyze` blocks other calls), while `stop`
//! always takes effect immediately.

use crate::analysis::classification::{classify_move, MoveClassification};
use crate::analysis::pipeline::{
    build_analysis, normalize_score, replay_san, AnalyzedMove, GameAnalysis, PositionEvaluation,
};
use crate::analysis::pgn::PgnDocument;
use crate::board::{Board, Move, Piece, PieceType, Side, Square};
use crate::engine::SearchBackend;
use crate::san::legal_moves_with_san;
use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub use crate::analysis::pipeline::ReplayResult;

/// The single Stockfish engine shared by every [`analyze_game`] call. Created
/// on first use and kept for the process lifetime; the mutex serialises access
/// (batches run sequentially, but this is safe even if they ever overlap).
static SHARED_SEARCH: OnceLock<Mutex<SearchBackend>> = OnceLock::new();

fn shared_search() -> Result<MutexGuard<'static, SearchBackend>, AnalysisError> {
    let mutex = SHARED_SEARCH.get_or_init(|| {
        match SearchBackend::new(16, 0) {
            Some(backend) => Mutex::new(backend),
            None => panic!("engine initialization failed: NNUE network unavailable"),
        }
    });
    Ok(mutex.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A legal move with both notations.
#[derive(Debug, uniffi::Record)]
pub struct EngineMove {
    /// Move in UCI notation, e.g. "e2e4".
    pub uci: String,
    /// Move in Standard Algebraic Notation, e.g. "Nf3", "exd5", "O-O", "e8=Q+".
    pub san: String,
}

/// Search limits for [`ChessEngine::analyze`]. All fields are optional; zero means
/// "no limit" for that field.
#[derive(Debug, uniffi::Record)]
pub struct SearchLimits {
    /// Maximum search depth in plies. 0 = no depth limit.
    pub depth: u32,
    /// Maximum search time in milliseconds. 0 = no time limit.
    pub movetime_ms: u64,
    /// Abort once this many nodes have been searched. 0 = no node limit.
    pub soft_nodes: u64,
    /// Hard node limit. 0 = no node limit. (Stockfish exposes one soft node
    /// cap; when both are set the larger applies.)
    pub hard_nodes: u64,
}

/// Result of a completed search.
#[derive(Debug, uniffi::Record)]
pub struct AnalysisResult {
    /// Best move found in UCI notation (e.g. "e2e4", "e7e8q"). Empty if there is no legal
    /// move (checkmate or stalemate).
    pub best_move: String,
    /// Score in centipawns from the side-to-move's perspective. Meaningless for mate scores;
    /// use `mate` instead.
    pub score: i32,
    /// Mate distance: > 0 means the side to move mates in N moves, < 0 means the side to move
    /// is mated in N moves, 0 means the position is not a forced mate.
    pub mate: i32,
    /// Depth the search completed, in plies.
    pub depth: i32,
    /// Total nodes searched.
    pub nodes: u64,
    /// Wall-clock time the search took, in milliseconds.
    pub time_ms: u64,
}

/// Errors returned by the [`ChessEngine`] methods.
#[derive(uniffi::Error, Debug)]
pub enum EngineError {
    /// The provided FEN string could not be parsed.
    InvalidFen(String),
    /// The provided move was not legal (or not well-formed) in the current position.
    IllegalMove(String),
    /// [`ChessEngine::analyze`] was called with no search limits at all (every
    /// field zero), which would block the calling thread indefinitely.
    NoSearchLimits,
    /// The search engine could not be initialized (missing network, etc.).
    EngineInit(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::InvalidFen(fen) => write!(f, "invalid FEN: {fen}"),
            EngineError::IllegalMove(mv) => write!(f, "illegal move: {mv}"),
            EngineError::NoSearchLimits => {
                write!(f, "analyze requires at least one search limit")
            }
            EngineError::EngineInit(m) => write!(f, "engine initialization failed: {m}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// Internal engine state, guarded by a mutex so the object can be shared across threads.
struct EngineInner {
    board: Board,
    search: SearchBackend,
}

/// A chess engine: position state plus search, ready for analysis.
#[derive(uniffi::Object)]
pub struct ChessEngine {
    inner: Mutex<EngineInner>,
    /// Raw handle for lock-free `stop()`: `sf_stop` only sets Stockfish's
    /// stop flag and `go()` clears it at the start of every search, so a
    /// stop between searches is harmless. Going through the mutex would
    /// deadlock against an in-flight `analyze`.
    handle: AtomicPtr<c_void>,
}

impl ChessEngine {
    /// Lock the engine state, tolerating poisoning from a previous panic.
    fn lock(&self) -> MutexGuard<'_, EngineInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl ChessEngine {
    /// Create a new engine. The NNUE network is embedded in the library;
    /// Stockfish initializes its tables on first use.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        let search = SearchBackend::new(0, 0)
            .expect("engine initialization failed: NNUE network unavailable");
        let handle = AtomicPtr::new(search.as_raw());
        Arc::new(Self {
            inner: Mutex::new(EngineInner {
                board: Board::new(),
                search,
            }),
            handle,
        })
    }

    /// The engine version (e.g. "0.1.0").
    pub fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Load a position from a FEN string. Half-move and full-move counters are optional.
    /// On error the position is left unchanged.
    pub fn set_fen(&self, fen: &str) -> Result<(), EngineError> {
        let board = match Board::from_fen(fen) {
            Ok(board) => board,
            Err(e) => return Err(EngineError::InvalidFen(format!("{e}: {fen}"))),
        };
        self.lock().board = board;
        Ok(())
    }

    /// The current position as a FEN string.
    pub fn get_fen(&self) -> String {
        self.lock().board.fen()
    }

    /// All legal moves in the current position, in UCI notation.
    pub fn legal_moves(&self) -> Vec<String> {
        self.lock()
            .board
            .legal_moves()
            .iter()
            .map(|m| m.to_uci())
            .collect()
    }

    /// All legal moves in the current position with both UCI and Standard
    /// Algebraic Notation (e.g. "Nf3", "exd5", "O-O", "e8=Q+"). Useful for
    /// replaying PGN games, which carry moves in SAN.
    pub fn legal_moves_detailed(&self) -> Vec<EngineMove> {
        legal_moves_with_san(&self.lock().board)
            .into_iter()
            .map(|(mv, san)| EngineMove {
                uci: mv.to_uci(),
                san,
            })
            .collect()
    }

    /// Play a move given in UCI notation (e.g. "e2e4", "e7e8q"). The move is validated against
    /// the legal move list; an illegal move returns an error and leaves the position unchanged.
    pub fn make_move(&self, uci: &str) -> Result<(), EngineError> {
        let candidate =
            Move::from_uci(uci).ok_or_else(|| EngineError::IllegalMove(uci.to_string()))?;
        let mut inner = self.lock();
        match inner.board.make(candidate) {
            Ok(()) => Ok(()),
            Err(_) => Err(EngineError::IllegalMove(uci.to_string())),
        }
    }

    /// Set the number of search threads used by `analyze`. Takes effect on
    /// the next search.
    pub fn set_threads(&self, threads: u32) {
        self.lock().search.set_threads(threads);
    }

    /// Resize the transposition table in megabytes. Clears the table.
    pub fn set_hash(&self, megabytes: u32) {
        self.lock().search.set_hash(megabytes);
    }

    /// Start a new game: reset per-search state. Stockfish keeps no
    /// per-game history beyond its (shared, self-managing) tables and
    /// clears its stop flag at the start of every search, so this is a
    /// no-op kept for API compatibility.
    pub fn new_game(&self) {}

    /// Search the current position and block until the search completes or the limits are
    /// reached. Intended to be called from a background thread. Call [`ChessEngine::stop`] from
    /// another thread to abort early.
    ///
    /// Returns [`EngineError::NoSearchLimits`] if every limit field is zero: an unbounded
    /// search would block the calling thread for a very long time, which is never what a
    /// caller means by "no limit" on all fields at once.
    pub fn analyze(&self, limits: SearchLimits) -> Result<AnalysisResult, EngineError> {
        if limits.depth == 0
            && limits.movetime_ms == 0
            && limits.soft_nodes == 0
            && limits.hard_nodes == 0
        {
            return Err(EngineError::NoSearchLimits);
        }

        let inner = self.lock();
        let fen = inner.board.fen();
        // Stockfish exposes one soft node cap; when both node fields are set
        // the larger (harder) limit governs.
        let nodes = limits.soft_nodes.max(limits.hard_nodes);
        let out = inner
            .search
            .search(&fen, limits.movetime_ms, limits.depth as i32, nodes)
            .ok_or_else(|| EngineError::EngineInit("search failed".into()))?;
        Ok(AnalysisResult {
            best_move: out.best_uci,
            score: out.score_cp,
            mate: out.mate_in,
            depth: out.depth,
            nodes: out.nodes,
            time_ms: out.time_ms,
        })
    }

    /// Signal a running search to stop as soon as possible. Safe to call from any thread,
    /// including while `analyze` is running on another thread (lock-free by design).
    pub fn stop(&self) {
        // SAFETY: the handle outlives the engine (Drop only runs after all
        // Arc references are gone, which requires no in-flight analyze).
        unsafe { crate::engine::stop_raw(self.handle.load(Relaxed)) };
    }
}

/// Initialise the engine's static lookup tables. Idempotent and thread-safe;
/// Stockfish self-initializes on first engine or board creation, so this is
/// kept only for API compatibility with the engine's clients.
#[uniffi::export]
pub fn init() {}

/// Point the persistent position-evaluation cache at a directory the client
/// owns (the cache file `positions.cache` is created inside it). Positions
/// reused by later analyses are served from the cache until they expire one
/// week after their last use. Call once at startup; calling again relocates
/// the cache.
#[uniffi::export]
pub fn configure_position_cache(directory: String) {
    let path = std::path::PathBuf::from(directory);
    let configured = std::fs::create_dir_all(&path)
        .map(|()| path.join("positions.cache"))
        .ok();
    crate::analysis::position_cache::configure(configured);
}

/// Parse a PGN document into its headers and main-line SAN moves.
/// Comments, variations, NAGs, move numbers, and results are stripped.
#[uniffi::export]
pub fn parse_pgn(text: String) -> PgnDocument {
    crate::analysis::pgn::parse_pgn(&text)
}

/// Replay SAN moves from the given start position (None/empty = standard
/// start position) into UCI moves plus the position before each move and the
/// final position. Failures are reported in the result, not as errors.
#[uniffi::export]
pub fn replay_game(start_fen: Option<String>, moves_san: Vec<String>) -> ReplayResult {
    replay_san(&moves_san, start_fen.as_deref())
}

/// Suggested analysis thread count: the number of high-performance cores
/// on Apple silicon, falling back to the OS's parallelism hint. The caller
/// clamps the result to the analysis bounds (2..=4).
fn analysis_thread_count() -> usize {
    #[cfg(target_vendor = "apple")]
    {
        // hw.perflevel0.physicalcpu: performance-core count (Apple silicon,
        // macOS 11+/iOS 14+). Not present on Intel or older systems.
        if let Some(cores) = sysctl_physical_cpu_count("hw.perflevel0.physicalcpu") {
            return cores;
        }
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
}

/// Read an integer sysctl by name (libSystem's `sysctlbyname`).
#[cfg(target_vendor = "apple")]
fn sysctl_physical_cpu_count(name: &str) -> Option<usize> {
    extern "C" {
        fn sysctlbyname(
            name: *const std::os::raw::c_char,
            oldp: *mut core::ffi::c_void,
            oldlenp: *mut usize,
            newp: *const core::ffi::c_void,
            newlen: usize,
        ) -> i32;
    }
    let mut value: i32 = 0;
    let mut len = std::mem::size_of::<i32>();
    let name_with_nul = format!("{name}\0").into_bytes();
    // SAFETY: sysctlbyname only reads the NUL-terminated name and writes at
    // most `len` bytes to `value`.
    let rc = unsafe {
        sysctlbyname(
            name_with_nul.as_ptr() as *const std::os::raw::c_char,
            std::ptr::addr_of_mut!(value).cast::<core::ffi::c_void>(),
            &mut len,
            core::ptr::null(),
            0,
        )
    };
    if rc == 0 && value > 0 {
        Some(value as usize)
    } else {
        None
    }
}

/// Errors from [`analyze_game`].
#[derive(uniffi::Error, Debug)]
pub enum AnalysisError {
    /// The game's moves could not be replayed (illegal or unknown move, or a
    /// bad start position), or the search engine could not run.
    ReplayFailed(String),
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnalysisError::ReplayFailed(message) => write!(f, "replay failed: {message}"),
        }
    }
}

impl std::error::Error for AnalysisError {}

/// Progress reporting for [`analyze_game`]. Implemented by the client; called
/// on the analysis thread as each position completes.
#[uniffi::export(callback_interface)]
pub trait AnalysisProgressListener: Send + Sync {
    fn on_progress(&self, completed: u32, total: u32);
}

/// Build stamp of this engine library: version + engine pin, the same stamp
/// the position cache uses. Analyses or caches stamped with a different
/// value were produced by a different build.
#[uniffi::export]
pub fn engine_build_stamp() -> String {
    crate::analysis::position_cache::engine_stamp()
}

/// The state of a position for game play: whether it is still being played,
/// and if not, who won (or that it is a draw). Used by the play-a-game mode
/// to end games correctly at checkmate and stalemate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GameOutcome {
    Ongoing,
    WhiteWins,
    BlackWins,
    Draw,
}

/// Classify `fen`: checkmate awards the win to the other side, stalemate (and
/// any other no-legal-moves dead end) is a draw. An unparseable position
/// reports Ongoing rather than inventing a result.
#[uniffi::export]
pub fn game_outcome(fen: String) -> GameOutcome {
    let Ok(board) = Board::from_fen(&fen) else {
        return GameOutcome::Ongoing;
    };
    let status = board.status();
    if !status.is_game_over() {
        return GameOutcome::Ongoing;
    }
    if status.checkmate {
        // The side to move is checkmated; the opponent wins.
        if board.side() == Side::White {
            GameOutcome::BlackWins
        } else {
            GameOutcome::WhiteWins
        }
    } else {
        GameOutcome::Draw
    }
}

/// A one-sentence explanation of why playing from->to is not legal in
/// `fen`, for display when the player attempts the move ("b6 is an illegal
/// move because the king is in check."). Returns None when the move is legal
/// or the inputs cannot be interpreted.
#[uniffi::export]
pub fn illegal_move_reason(fen: String, from: String, to: String) -> Option<String> {
    if from.len() != 2 || to.len() != 2 {
        return None;
    }
    let board = Board::from_fen(&fen).ok()?;
    let mv = Move::from_uci(&format!("{from}{to}"))?;
    let from_sq = mv.from;
    let to_sq = mv.to;
    let Some(piece) = board.piece_at(from_sq) else {
        return None; // nothing there; the UI never asks about empty squares
    };
    if board.side_at(from_sq) != Some(board.side()) {
        let side = if board.side() == Side::White {
            "White"
        } else {
            "Black"
        };
        return Some(format!("It's {side}'s move."));
    }
    // Already legal? (Any promotion variant counts.)
    if board
        .legal_moves()
        .iter()
        .any(|m| m.from == from_sq && m.to == to_sq)
    {
        return None;
    }

    let piece_word = piece_word(piece);
    // Does the piece move that way at all, ignoring checks?
    if !piece_can_move_to(&board, piece, from_sq, to_sq) {
        return Some(format!("The {piece_word} can't move to {to}."));
    }

    // The shape is fine; the king makes it illegal.
    if board.status().in_check {
        return Some(format!(
            "{to} is illegal because the king is in check."
        ));
    }
    if crate::analysis::tactics::absolutely_pinned(&board, board.side(), board.side().opposite())
        .contains(&from_sq)
    {
        return Some(format!(
            "The {piece_word} is pinned — {to} would leave the king in check."
        ));
    }
    // Relative pins, king-to-king adjacency, and everything else that leaves
    // the king attacked: simulate and check.
    let mut after = board.clone();
    if after.make(mv).is_err() {
        return Some(format!("{to} is not legal in this position."));
    }
    if after.status().in_check {
        return Some(format!(
            "{to} is illegal because it would leave the king in check."
        ));
    }
    // Castling-through-check and other exotic rules land here.
    Some(format!("{to} is not legal in this position."))
}

fn piece_word(piece: Piece) -> &'static str {
    match piece.kind {
        PieceType::Pawn => "pawn",
        PieceType::Knight => "knight",
        PieceType::Bishop => "bishop",
        PieceType::Rook => "rook",
        PieceType::Queen => "queen",
        PieceType::King => "king",
    }
}

/// Whether the piece's geometry allows from->to at all, ignoring checks and
/// pins (a pawn counts its pushes and captures; everyone else uses the
/// attack generators).
fn piece_can_move_to(board: &Board, piece: Piece, from: Square, to: Square) -> bool {
    let target = 1u64 << to.index();
    if piece.kind == PieceType::Pawn {
        // Captures (and the en passant square) via the pawn attack map.
        if board.attacks_from(from, piece) & target != 0 {
            return true;
        }
        // Pushes: straight ahead, one square — or two from the start rank.
        let (ff, fr) = (from.file() as i32, from.rank() as i32);
        let (tf, tr) = (to.file() as i32, to.rank() as i32);
        if ff != tf {
            return false;
        }
        let dir = if board.side() == Side::White {
            1
        } else {
            -1
        };
        let steps = tr - fr;
        let start_rank = if board.side() == Side::White { 1 } else { 6 };
        let ok = steps == dir
            || (steps == 2 * dir
                && fr == start_rank
                && board
                    .piece_at(
                        Square::from_parts(tf as u8, (fr + dir) as u8)
                            .expect("intermediate square is on the board"),
                    )
                    .is_none());
        if !ok {
            return false;
        }
        return board.piece_at(to).is_none();
    }
    board.attacks_from(from, piece) & target != 0
}

/// Which positions need a real evaluation. Position i feeds move i's
/// judgement (its "before") and move i-1's (its "after"); when both moves
/// are book moves, the position can stay unsearched. `fens` has one more
/// entry than `moves` (the position after the last move).
fn positions_needing_evaluations(moves: &[AnalyzedMove], fens: &[String]) -> Vec<bool> {
    use crate::analysis::book::is_book_move;
    let book: Vec<bool> = moves
        .iter()
        .enumerate()
        .map(|(i, mv)| is_book_move(&fens[i], &mv.uci))
        .collect();
    (0..fens.len())
        .map(|i| {
            let as_before = i < book.len() && !book[i];
            let as_after = i > 0 && !book[i - 1];
            as_before || as_after
        })
        .collect()
}

/// Per-move accuracy percentage for a centipawn loss, using the same curve
/// as full-game accuracy. Exposed so clients can compute aggregate
/// accuracy — e.g. per game phase — without re-implementing the formula.
#[uniffi::export]
pub fn move_accuracy_percent(for_cp_loss: i32) -> f64 {
    crate::analysis::classification::accuracy_percent(for_cp_loss)
}

/// Classify one move played outside the game's main line (free exploration),
/// using the same bands and mate normalisation as [`analyze_game`].
///
/// - `before_score` / `before_mate`: the engine result for the position the
///   move was played from (the mover's perspective — the side to move there).
/// - `after_score` / `after_mate`: the engine result for the resulting
///   position (its side to move is the opponent, so scores read from their
///   perspective; this function flips the sign).
/// - `before_best`: the engine's best move at the position before the move,
///   for the "is this the engine's top choice?" check; `None` skips it.
/// - `played`: the move played, in UCI notation.
#[uniffi::export]
pub fn classify_explored_move(
    before_score: i32,
    before_mate: i32,
    after_score: i32,
    after_mate: i32,
    before_best: Option<String>,
    played: String,
) -> MoveClassification {
    let eval_before = normalize_score(before_score, before_mate);
    // The resulting position is from the opponent's perspective; flip it so
    // both ends of the comparison share the mover's frame, exactly like the
    // game-analysis pipeline.
    let eval_after = -normalize_score(after_score, after_mate);
    let loss = eval_before - eval_after;
    let is_best = before_best
        .as_deref()
        .is_some_and(|best| !best.is_empty() && best == played);
    // No brilliant detection for explored moves: it needs a two-ply material
    // comparison across the game pipeline, and a sacrificial best move still
    // classifies as Best here.
    classify_move(loss, is_best, false, eval_before, eval_after)
}

/// Full game analysis: replays the SAN moves, evaluates every position with
/// the engine, and returns per-move classifications, centipawn losses, and
/// per-side accuracy. Runs on the calling thread; report progress through
/// `listener`.
#[uniffi::export]
pub fn analyze_game(
    start_fen: Option<String>,
    moves_san: Vec<String>,
    movetime_ms: u64,
    listener: Box<dyn AnalysisProgressListener>,
) -> Result<GameAnalysis, AnalysisError> {
    if movetime_ms == 0 {
        return Err(AnalysisError::ReplayFailed(
            "movetime_ms must be positive".to_string(),
        ));
    }

    let replay = replay_san(&moves_san, start_fen.as_deref());
    if let Some(message) = replay.error_message {
        return Err(AnalysisError::ReplayFailed(message));
    }

    let analyzed: Vec<AnalyzedMove> = replay
        .moves
        .iter()
        .zip(moves_san.iter())
        .map(|(uci, san)| AnalyzedMove {
            uci: uci.clone(),
            san: san.clone(),
        })
        .collect();

    // Book moves need no quality judgement, so a position only has to be
    // searched when a NON-book move uses its evaluation: as the move's own
    // "before" position, or as the "after" position of the previous move.
    // Opening theory therefore costs zero searches; the first deviation is
    // where the engine starts working.
    let position_evals_needed = positions_needing_evaluations(&analyzed, &replay.fens);

    // One engine shared across the whole batch. Constructing a Stockfish
    // engine reloads the ~98MB NNUE net and its shared-memory replica, so
    // building one per game was both slow and, on a long batch, fatal: a
    // 100-game run hung loading the net for game 64 as the create/destroy
    // cycling exhausted shared memory. Reusing a single engine loads the net
    // once, and the transposition table even warms up across games that
    // share openings.
    let search = shared_search()?;
    // Search each position on the device's high-performance cores only
    // (efficiency cores would lag the shared search), at least 2 threads,
    // capped at 4 to bound battery and thermal cost on phones.
    let threads = analysis_thread_count().clamp(2, 4);
    search.set_threads(threads as u32);

    let total = replay.fens.len();
    let mut evals: Vec<PositionEvaluation> = Vec::with_capacity(total);
    for (index, fen) in replay.fens.iter().enumerate() {
        if !position_evals_needed[index] {
            // Nothing judges this position: a placeholder keeps the
            // one-evaluation-per-position invariant without searching it.
            // Book moves are classified from the book alone.
            evals.push(PositionEvaluation {
                best_uci: String::new(),
                best_san: None,
                best_score_cp: 0,
                depth: 0,
                second_best_margin_cp: None,
            });
            listener.on_progress((index + 1) as u32, total as u32);
            continue;
        }
        // Positions repeat heavily across games; serve them from the
        // persistent cache (keyed by position AND search budget) when fresh.
        let cache_key = format!("{fen}|{movetime_ms}");
        // with_cache yields Option<Option<eval>> (no cache configured vs. miss).
        let cached =
            crate::analysis::position_cache::with_cache(|cache| cache.get(&cache_key)).flatten();
        let evaluation = if let Some(hit) = cached {
            hit
        } else {
            let board = Board::from_fen(fen)
                .map_err(|e| AnalysisError::ReplayFailed(format!("position {index}: {e}")))?;
            // The full time budget: mate values must stay consistent
            // between analyses (an early mate stop once froze longer mates
            // than the search could have proven — see history).
            let out = search
                .search(fen, movetime_ms, 0, 0)
                .ok_or_else(|| AnalysisError::ReplayFailed("search failed".into()))?;
            let best_uci = out.best_uci;
            let best_san = legal_moves_with_san(&board)
                .into_iter()
                .find(|(mv, _)| mv.to_uci() == best_uci)
                .map(|(_, san)| san);
            let evaluation = PositionEvaluation {
                best_uci,
                best_san,
                best_score_cp: normalize_score(out.score_cp, out.mate_in),
                depth: out.depth,
                second_best_margin_cp: None,
            };
            crate::analysis::position_cache::with_cache(|cache| {
                cache.put(&cache_key, evaluation.clone())
            });
            evaluation
        };
        evals.push(evaluation);
        listener.on_progress((index + 1) as u32, total as u32);
    }

    crate::analysis::position_cache::with_cache(|cache| cache.save());

    // Brilliant necessity pass: only positions whose engine-best move
    // already has the brilliant SHAPE (quiet piece sacrifice, sound after
    // the opponent's best reply) pay for a second, restricted search. It
    // searches every legal move EXCEPT the best, so the outcome is the
    // position's second-best score; the margin between the two decides
    // whether the sacrifice was necessary (Brilliant) or merely preferred
    // (Best). Brilliant-shaped positions are rare, so the extra cost is
    // negligible — and it deliberately runs AFTER the cache save, since the
    // margin is a property of the position+best-move pair, not of the
    // cached evaluation.
    for index in crate::analysis::pipeline::brilliant_candidate_positions(
        &analyzed, &replay.fens, &evals,
    ) {
        let fen = replay.fens[index].clone();
        let best_uci = evals[index].best_uci.clone();
        let Ok(board) = Board::from_fen(&fen) else { continue };
        let alternatives: Vec<String> = legal_moves_with_san(&board)
            .into_iter()
            .map(|(mv, _)| mv.to_uci())
            .filter(|uci| *uci != best_uci)
            .collect();
        let margin = if alternatives.is_empty() {
            // The best move is the only legal move: necessity is trivial.
            crate::analysis::pipeline::NO_ALTERNATIVE_MARGIN_CP
        } else {
            match search.search_moves(&fen, movetime_ms, &alternatives) {
                Some(out) => {
                    evals[index].best_score_cp - normalize_score(out.score_cp, out.mate_in)
                }
                None => continue,
            }
        };
        evals[index].second_best_margin_cp = Some(margin);
    }

    // Stamp the analysis with the engine's build fingerprint as well as the
    // version, so clients can recognise analyses produced by a different
    // build (e.g. after explanation wording changes) and refresh them.
    let engine_info = format!("{}/{}ms", engine_build_stamp(), movetime_ms);
    Ok(build_analysis(&analyzed, &replay.fens, &evals, &engine_info))
}
#[cfg(test)]
mod tests {
    use super::*;

    const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    fn startpos_engine() -> Arc<ChessEngine> {
        let e = ChessEngine::new();
        e.set_fen(STARTPOS).unwrap();
        e
    }

    #[test]
    fn set_fen_and_read_back() {
        let e = startpos_engine();
        assert_eq!(e.get_fen(), STARTPOS);
        assert_eq!(e.legal_moves().len(), 20);
        assert!(!e.version().is_empty());
    }

    #[test]
    fn make_move_and_illegal() {
        let e = startpos_engine();
        e.make_move("e2e4").unwrap();
        assert_eq!(
            e.get_fen(),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
        );
        assert!(e.make_move("e7e8").is_err());
        // Position unchanged after the rejected move.
        assert_eq!(
            e.get_fen(),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
        );
    }

    #[test]
    fn analyze_reports_best_move_score_and_mate() {
        let e = startpos_engine();
        let result = e
            .analyze(SearchLimits {
                depth: 0,
                movetime_ms: 1_000,
                soft_nodes: 0,
                hard_nodes: 0,
            })
            .unwrap();
        assert!(!result.best_move.is_empty());
        assert!(result.depth > 0);
        assert!(result.nodes > 0);
        // A 1s search from startpos is nowhere near mate.
        assert_eq!(result.mate, 0);
    }

    #[test]
    fn fixture_game_classifies_a_queen_hang_as_a_blunder() {
        // Output-level regression: the app's whole value proposition is the
        // classification. 1.e4 e5 2.Qh5 Nf6 3.Nc3?? ignores the attack on
        // the queen — Black simply takes it. The pipeline must label the
        // ignoring move a mistake-or-worse with a large centipawn loss and
        // an explanation. (An earlier draft hung the queen on move 2 and the
        // engine correctly called that only ~50cp: the queen retreats, so
        // nothing is actually lost.)
        // Classifications, training pauses, and puzzle generation all key
        // off these fields.
        struct NoopListener;
        impl AnalysisProgressListener for NoopListener {
            fn on_progress(&self, _completed: u32, _total: u32) {}
        }
        let analysis = analyze_game(
            None,
            vec![
                "e4".into(),
                "e5".into(),
                "Qh5".into(),
                "Nf6".into(),
                "Nc3".into(),
            ],
            300,
            Box::new(NoopListener),
        )
        .expect("analysis failed");

        assert_eq!(analysis.plies.len(), 5);

        let ignoring = &analysis.plies[4];
        assert_eq!(ignoring.san, "Nc3");
        assert_eq!(ignoring.color, "w");
        assert!(
            matches!(
                ignoring.classification,
                Some(MoveClassification::Blunder) | Some(MoveClassification::Mistake)
            ),
            "Nc3?? classified as {:?} (cp_loss {})",
            ignoring.classification,
            ignoring.cp_loss
        );
        assert!(ignoring.cp_loss >= 400, "cp_loss {}", ignoring.cp_loss);
        assert!(
            ignoring.explanation.is_some(),
            "mistakes and blunders carry an explanation"
        );
    }

    #[test]
    fn chess960_positions_are_playable() {
        // Chess960 support rides on Stockfish itself: the shim's Board must
        // accept a 960 start position and generate its legal moves,
        // including the immediate castle (verified against Stockfish's own
        // move list — the geometry differs from standard chess).
        let fen = "rnbbqrkn/pppppppp/8/8/8/8/PPPPPPPP/RNBBQKRN w KQkq - 0 1";
        let board = crate::board::Board::from_fen(fen).expect("960 FEN must parse");
        let legal = crate::san::legal_moves_with_san(&board);
        assert_eq!(legal.len(), 20, "a 960 start position has 20 legal moves");
        assert!(
            legal.iter().any(|(_, san)| san == "O-O"),
            "the immediate castle should be legal in this arrangement"
        );

        // And the analysis pipeline replays a game from a 960 start.
        let replay = crate::analysis::pipeline::replay_san(
            &["d4".to_string(), "d5".to_string()],
            Some(fen),
        );
        assert!(replay.error_message.is_none(), "960 replay failed: {:?}", replay.error_message);
        assert_eq!(replay.moves.len(), 2);
    }

    #[test]
    fn sparse_endgame_scores_stay_on_a_meaningful_scale() {
        // Regression: SF19 formats near-win internal scores through a
        // material-scaled transform that can emit absurd "centipawn"
        // values in material-sparse positions (observed +9165cp here).
        // The shim clamps non-mate scores to ±3000 so the cp-loss
        // classification bands stay meaningful. This position's search is
        // chaotic (draw / crush / mate-in-21 all surface across runs),
        // so assert the scale invariant, not a specific score.
        let fen = "8/5k2/6p1/8/8/8/5PPP/6K1 w - - 0 1";
        let e = ChessEngine::new();
        e.set_fen(fen).unwrap();
        for _ in 0..4 {
            let result = e
                .analyze(SearchLimits {
                    depth: 0,
                    movetime_ms: 500,
                    soft_nodes: 0,
                    hard_nodes: 0,
                })
                .unwrap();
            if result.mate != 0 {
                continue; // a genuine mate report is fine
            }
            assert!(
                result.score.abs() <= 3000,
                "score {} escaped the clamp in a sparse endgame",
                result.score
            );
        }
    }

    #[test]
    fn depth_limit_completes_at_requested_depth() {
        let e = startpos_engine();
        let result = e
            .analyze(SearchLimits {
                depth: 12,
                movetime_ms: 0,
                soft_nodes: 0,
                hard_nodes: 0,
            })
            .unwrap();
        assert!(
            result.depth >= 12,
            "depth limit 12 completed at {}",
            result.depth
        );
    }

    #[test]
    fn no_limits_is_an_error() {
        let e = startpos_engine();
        assert!(matches!(
            e.analyze(SearchLimits {
                depth: 0,
                movetime_ms: 0,
                soft_nodes: 0,
                hard_nodes: 0
            }),
            Err(EngineError::NoSearchLimits)
        ));
    }

    #[test]
    fn a_single_legal_move_is_searched_not_static_evaluated() {
        // White is in check from the rook on e1 with exactly one legal move:
        // Nxe1 (the king is boxed by its own pawns and the rank is covered;
        // every other move ignores the check). After Nxe1, Qxe1 is mate.
        let fen = "k3q3/8/8/8/8/5N2/5PPP/4r1K1 w - - 0 1";
        let e = ChessEngine::new();
        e.set_fen(fen).unwrap();
        assert_eq!(e.legal_moves().len(), 1, "fixture must have one legal move");
        let result = e
            .analyze(SearchLimits {
                depth: 0,
                movetime_ms: 2_000,
                soft_nodes: 0,
                hard_nodes: 0,
            })
            .unwrap();
        assert_eq!(result.best_move, "f3e1", "the only legal move");
        assert!(
            result.mate < 0,
            "white is mated on move {n}; got score {s} mate {m}",
            n = -result.mate,
            s = result.score,
            m = result.mate
        );
    }

    #[test]
    fn move_accuracy_percent_matches_the_game_curve() {
        // Perfect play is 100; larger losses decay toward 0; the value is
        // monotone — the property any aggregate (phase accuracy) relies on.
        assert!((move_accuracy_percent(0) - 100.0).abs() < 1e-9);
        let small = move_accuracy_percent(50);
        let large = move_accuracy_percent(300);
        assert!(small > large && large > 0.0 && small <= 100.0);
        // Negative losses (gains) clamp to the perfect-play value.
        assert!((move_accuracy_percent(-50) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn illegal_move_reasons_explain_the_king() {
        // White Ke1 is in check from the e8 rook; Rb1 neither blocks nor
        // captures.
        let reason = illegal_move_reason(
            "4r2k/8/8/8/8/8/8/R3K3 w - - 0 1".into(),
            "a1".into(),
            "b1".into(),
        );
        assert_eq!(
            reason.as_deref(),
            Some("b1 is illegal because the king is in check.")
        );

        // A legal move has no reason.
        assert_eq!(
            illegal_move_reason(STARTPOS.into(), "e2".into(), "e4".into()),
            None
        );
    }

    #[test]
    fn illegal_move_reasons_explain_piece_geometry_and_pins() {
        // The knight simply does not move to d1.
        let reason = illegal_move_reason(
            "4k3/8/8/8/3N4/8/8/4K3 w - - 0 1".into(),
            "d4".into(),
            "d1".into(),
        );
        assert_eq!(reason.as_deref(), Some("The knight can't move to d1."));

        // The e5 knight (fourth FEN field is rank 5) is absolutely pinned by
        // the e8 rook; any knight move opens the file.
        let reason = illegal_move_reason(
            "4r1k1/8/8/4N3/8/8/8/4K3 w - - 0 1".into(),
            "e5".into(),
            "f7".into(),
        );
        let reason = reason.unwrap_or_default();
        assert!(reason.contains("pinned"), "{reason}");
        assert!(reason.contains("f7"), "{reason}");

        // Dragging the opponent's piece.
        let reason = illegal_move_reason(
            "4k3/8/8/8/3N4/8/8/4K3 w - - 0 1".into(),
            "e8".into(),
            "d7".into(),
        );
        assert_eq!(reason.as_deref(), Some("It's White's move."));
    }

    #[test]
    fn game_outcome_classifies_terminals() {
        // Scholar's mate finished (1.f3 e5 2.g4 Qh4#): white to move is
        // checkmated, so black wins.
        assert_eq!(
            game_outcome(
                "rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3".into()
            ),
            GameOutcome::BlackWins
        );
        // Classic stalemate: black king h8 has no move and is not in check.
        assert_eq!(
            game_outcome("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1".into()),
            GameOutcome::Draw
        );
        // The start position is still being played.
        assert_eq!(game_outcome(STARTPOS.into()), GameOutcome::Ongoing);
        // Garbage never invents a result.
        assert_eq!(game_outcome("not a fen".into()), GameOutcome::Ongoing);
    }

    #[test]
    fn book_openings_need_no_position_searches() {
        // A pure opening-theory game: every position can stay unsearched.
        let sans: Vec<String> = ["e4", "e5", "Nf3", "Nc6"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let replay = crate::analysis::pipeline::replay_san(&sans, None);
        assert!(replay.error_message.is_none());
        let moves: Vec<AnalyzedMove> = replay
            .moves
            .iter()
            .zip(sans.iter())
            .map(|(uci, san)| AnalyzedMove {
                uci: uci.clone(),
                san: san.clone(),
            })
            .collect();
        let needed = positions_needing_evaluations(&moves, &replay.fens);
        assert!(!needed.iter().any(|&n| n), "pure book game searched: {needed:?}");
    }

    #[test]
    fn the_first_deviation_is_where_searching_starts() {
        // Four book moves, then 5.d3 (not in the book): only the position
        // before the deviation and the position after it need evaluation.
        let sans: Vec<String> = ["e4", "e5", "Nf3", "Nc6", "d3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let replay = crate::analysis::pipeline::replay_san(&sans, None);
        assert!(replay.error_message.is_none());
        let moves: Vec<AnalyzedMove> = replay
            .moves
            .iter()
            .zip(sans.iter())
            .map(|(uci, san)| AnalyzedMove {
                uci: uci.clone(),
                san: san.clone(),
            })
            .collect();
        let needed = positions_needing_evaluations(&moves, &replay.fens);
        assert_eq!(needed, vec![false, false, false, false, true, true]);
    }

    #[test]
    fn engine_build_stamp_format() {
        let stamp = engine_build_stamp();
        assert!(stamp.starts_with(env!("CARGO_PKG_VERSION")), "{stamp}");
        // The '+' separates the version from the engine pin; analyses and
        // caches compare whole stamps.
        assert!(stamp.contains('+'), "{stamp}");
    }

    #[test]
    fn search_moves_restricted_to_the_given_list() {
        // sf_search_moves searches exactly the given root moves, so it can
        // report a position's second best: restrict to every legal move
        // except the full search's best.
        let backend = SearchBackend::new(0, 1).expect("engine loads");
        let full = backend.search(STARTPOS, 200, 0, 0).expect("search");
        let board = Board::from_fen(STARTPOS).expect("board");
        let others: Vec<String> = legal_moves_with_san(&board)
            .into_iter()
            .map(|(mv, _)| mv.to_uci())
            .filter(|uci| *uci != full.best_uci)
            .collect();
        assert!(!others.is_empty());
        let second = backend
            .search_moves(STARTPOS, 200, &others)
            .expect("restricted search");
        // The excluded move never wins, and the second-best never scores
        // above the best.
        assert_ne!(second.best_uci, full.best_uci);
        assert!(second.score_cp <= full.score_cp);
        // Restricting to just the best move reproduces the full search.
        let only = backend
            .search_moves(STARTPOS, 200, &[full.best_uci.clone()])
            .expect("restricted search");
        assert_eq!(only.best_uci, full.best_uci);
    }

    #[test]
    fn classify_explored_move_bands() {
        // The engine's top choice is Best; a non-best move within 30cp is
        // Excellent; a 280cp loss is a Mistake; anything worse is a Blunder.
        assert_eq!(
            classify_explored_move(100, 0, -95, 0, Some("e2e4".into()), "e2e4".into()),
            MoveClassification::Best
        );
        assert_eq!(
            classify_explored_move(100, 0, -95, 0, Some("d2d4".into()), "e2e4".into()),
            MoveClassification::Excellent
        );
        assert_eq!(
            classify_explored_move(100, 0, 180, 0, Some("d2d4".into()), "e2e4".into()),
            MoveClassification::Mistake
        );
        assert_eq!(
            classify_explored_move(100, 0, 250, 0, Some("d2d4".into()), "e2e4".into()),
            MoveClassification::Blunder
        );
        // No known best move: never classified as Best.
        assert_eq!(
            classify_explored_move(100, 0, -100, 0, None, "e2e4".into()),
            MoveClassification::Excellent
        );
    }

    #[derive(Default)]
    struct CountingListener(std::sync::atomic::AtomicU32);

    impl AnalysisProgressListener for CountingListener {
        fn on_progress(&self, _completed: u32, _total: u32) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[test]
    fn analyze_game_end_to_end() {
        // Four book moves plus a deviation: the book positions cost zero
        // searches, the deviation triggers one real 100ms search. (d3 is
        // off-book here — Bc4 would still be Italian-theory book.)
        let sans: Vec<String> = ["e4", "e5", "Nf3", "Nc6", "d3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let listener = CountingListener::default();
        let analysis =
            analyze_game(None, sans.clone(), 100, Box::new(listener)).expect("analysis");
        assert_eq!(analysis.plies.len(), 5);
        // The first two moves are book moves.
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Book)
        );
        // The engine stamp carries the movetime for staleness checks.
        assert!(
            analysis.engine_info.ends_with("/100ms"),
            "{}",
            analysis.engine_info
        );
        // White played the deviation, so only White's accuracy exists;
        // Black's moves were all book and contribute no judged losses.
        assert!(analysis.accuracy_white.is_some());
        assert!(analysis.accuracy_black.is_none());
    }

    #[test]
    fn analyze_game_rejects_bad_input() {
        assert!(analyze_game(
            None,
            vec!["Qd3".into()],
            100,
            Box::new(CountingListener::default())
        )
        .is_err());
        assert!(analyze_game(
            None,
            vec!["e4".into()],
            0,
            Box::new(CountingListener::default())
        )
        .is_err());
    }
}

#[cfg(test)]
mod terminal_eval_tests {
    use super::*;
    use crate::analysis::pipeline::MATE_BASE;
    use crate::engine::SearchBackend;

    struct Noop;
    impl AnalysisProgressListener for Noop {
        fn on_progress(&self, _completed: u32, _total: u32) {}
    }

    /// Regression: the eval of the checkmating move itself must stay
    /// decisive. A terminal position has nothing to search and the engine
    /// once answered with a zero score, so the review's eval bar reset to
    /// 50/50 on exactly the move that ended the game.
    #[test]
    fn mated_final_position_keeps_decisive_eval() {
        let sans: Vec<String> = ["f3", "e5", "g4", "Qh4#"].iter().map(|s| s.to_string()).collect();
        let analysis = analyze_game(None, sans, 100, Box::new(Noop)).expect("analysis");
        let last = analysis.plies.last().expect("plies");
        assert_eq!(last.san, "Qh4#");
        // The delivering side (Black) stands at the top of the mate scale
        // after the mating move, not at zero.
        assert!(
            last.eval_after_cp >= MATE_BASE,
            "eval_after_cp = {}",
            last.eval_after_cp
        );
    }

    /// A stalemate reads as equal, with no best move — the search layer
    /// decides terminal positions without consulting the engine.
    #[test]
    fn stalemate_search_reads_equal() {
        let backend = SearchBackend::new(0, 0).expect("backend");
        // Black Kh8 has no legal move and is not in check.
        let out = backend
            .search("7k/8/6Q1/8/8/8/8/K7 b - - 0 1", 100, 0, 0)
            .expect("search");
        assert_eq!(out.best_uci, "");
        assert_eq!(out.score_cp, 0);
    }

    /// Checkmate reads as the worst score for the side to move.
    #[test]
    fn checkmate_search_reads_worst() {
        let backend = SearchBackend::new(0, 0).expect("backend");
        let out = backend
            .search("rnb1kbnr/pppp1ppp/8/4p3/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3", 100, 0, 0)
            .expect("search");
        assert_eq!(out.best_uci, "");
        assert_eq!(out.score_cp, -MATE_BASE);
    }
}
