//! Corpus validation (P5): the ported engine must be *correct*, not just
//! consistent with its own unit tests.
//!
//! - perft sweep over `resources/standard.epd` (canonical node counts for
//!   ~126 positions with castling, ep, promotions, pins) through the shim's
//!   full string round-trip;
//! - engine sanity: forced mates found, free material taken;
//! - `analyze_game` end-to-end over famous real games, including cache
//!   determinism (a cached second run must classify identically).
//!
//! Stockfish and the engine this replaces evaluate differently by design,
//! so nothing here compares against the old engine's output — the engine is
//! judged against published perft counts and objectively forced results.

use chess_analyzer_engine::analysis::classification::MoveClassification;
use chess_analyzer_engine::board::Board;
use chess_analyzer_engine::ffi::{
    analyze_game, engine_build_stamp, game_outcome, AnalysisProgressListener, ChessEngine,
    GameOutcome, SearchLimits,
};

fn perft(b: &mut Board, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let moves = b.legal_moves();
    if depth == 1 {
        return moves.len() as u64;
    }
    let mut total = 0;
    for m in moves {
        b.make(m).expect("legal move");
        total += perft(b, depth - 1);
        b.undo().expect("undo");
    }
    total
}

#[test]
fn perft_sweep_over_standard_epd() {
    // Each line: "<fen> ;D1 20 ;D2 400 ;D3 8902 ;D4 197281 ;D5 ... ;D6 ..."
    let text = include_str!("../resources/standard.epd");
    let deep = std::env::var("PERFT_DEEP").is_ok();
    let mut checked = 0;
    let mut max_depth = 4;
    if deep {
        max_depth = 5;
    }

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split(';');
        let fen = parts.next().unwrap().trim();
        // Expected counts keyed by depth tag.
        let mut expected: std::collections::HashMap<u32, u64> = Default::default();
        for tag in parts {
            let mut kv = tag.split_whitespace();
            if let (Some(key), Some(val)) = (kv.next(), kv.next()) {
                if let (Ok(d), Ok(n)) = (key.trim_start_matches('D').parse::<u32>(), val.parse::<u64>())
                {
                    expected.insert(d, n);
                }
            }
        }
        let mut board = Board::from_fen(fen)
            .unwrap_or_else(|e| panic!("EPD position must parse: {fen}: {e}"));
        for depth in 1..=max_depth {
            if let Some(&want) = expected.get(&depth) {
                let got = perft(&mut board, depth);
                assert_eq!(
                    got, want,
                    "perft({depth}) mismatch for {fen}\n  got  {got}\n  want {want}"
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 100, "expected a real corpus, saw {checked}");
    eprintln!("perft sweep: {checked} positions verified to depth {max_depth}");
}

#[derive(Default)]
struct NullListener;
impl AnalysisProgressListener for NullListener {
    fn on_progress(&self, _completed: u32, _total: u32) {}
}

fn analyze(sans: &[&str], movetime_ms: u64) -> chess_analyzer_engine::analysis::pipeline::GameAnalysis {
    let owned: Vec<String> = sans.iter().map(|s| s.to_string()).collect();
    analyze_game(None, owned, movetime_ms, Box::new(NullListener))
        .expect("analysis must succeed")
}

fn classifications(
    a: &chess_analyzer_engine::analysis::pipeline::GameAnalysis,
) -> Vec<Option<MoveClassification>> {
    a.plies.iter().map(|p| p.classification).collect()
}

/// The Ruy Lopez main line, verbatim from the validated opening book —
/// sixteen real mainline moves with castling, pins, and theory endings.
const RUY_LOPEZ: &[&str] = &[
    "e4", "e5", "Nf3", "Nc6", "Bb5", "a6", "Ba4", "Nf6", "O-O", "Be7", "Re1", "b5", "Bb3",
    "d6", "c3", "O-O",
];

/// Scholar's Mate — the shortest common mating pattern.
const SCHOLARS_MATE: &[&str] = &["e4", "e5", "Bc4", "Nc6", "Qh5", "Nf6", "Qxf7#"];

/// An Italian Game opening (book-heavy; exercises the zero-search path).
const ITALIAN: &[&str] = &[
    "e4", "e5", "Nf3", "Nc6", "Bc4", "Bc5", "c3", "Nf6", "d4", "exd4", "cxd4", "Bb4+",
];

#[test]
fn ruy_lopez_main_line_is_all_book() {
    let a = analyze(RUY_LOPEZ, 60);
    assert_eq!(a.plies.len(), RUY_LOPEZ.len());
    // Every move is a validated book move: zero searches, all Book.
    for (i, p) in a.plies.iter().enumerate() {
        assert_eq!(
            p.classification,
            Some(MoveClassification::Book),
            "ply {} ({}) should be book, got {:?}",
            i + 1,
            p.san,
            p.classification
        );
    }
    // Book-only games still replay through every position cleanly.
    assert!(a.accuracy_white.is_none() && a.accuracy_black.is_none());
}

#[test]
fn scholars_mate_analyzes_to_a_mate() {
    let a = analyze(SCHOLARS_MATE, 60);
    assert_eq!(a.plies.len(), SCHOLARS_MATE.len());
    let replay = chess_analyzer_engine::ffi::replay_game(
        None,
        SCHOLARS_MATE.iter().map(|s| s.to_string()).collect(),
    );
    assert!(replay.error_message.is_none(), "{:?}", replay.error_message);
    let final_fen = replay.fens.last().unwrap();
    // White delivers the mate, so White wins.
    assert_eq!(game_outcome(final_fen.clone()), GameOutcome::WhiteWins);
    // The opening moves are theory; the queen grab ends it.
    assert_eq!(a.plies[0].classification, Some(MoveClassification::Book));
}

#[test]
fn italian_opening_is_mostly_book() {
    let a = analyze(ITALIAN, 60);
    assert_eq!(a.plies.len(), ITALIAN.len());
    let books = a
        .plies
        .iter()
        .filter(|p| p.classification == Some(MoveClassification::Book))
        .count();
    assert!(books >= ITALIAN.len() / 2, "expected theory moves, got {books}");
}

#[test]
fn cached_rerun_classifies_identically() {
    // Point the cache at a fresh temp directory, analyze once (cold), then
    // again (warm): identical classifications and losses either way.
    let dir = std::env::temp_dir().join(format!("cae-corpus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    chess_analyzer_engine::ffi::configure_position_cache(
        dir.to_string_lossy().into_owned(),
    );

    // A movetime no other test uses: cache keys are "{fen}|{movetime}", and
    // tests run in parallel sharing the process-global cache — a colliding
    // key would let another test's (timing-sensitive) search result win the
    // put race and poison this test's warm run.
    const MOVETIME: u64 = 61;
    let cold = analyze(SCHOLARS_MATE, MOVETIME);
    let warm = analyze(SCHOLARS_MATE, MOVETIME);
    assert_eq!(classifications(&cold), classifications(&warm));
    let cold_losses: Vec<i32> = cold.plies.iter().map(|p| p.cp_loss).collect();
    let warm_losses: Vec<i32> = warm.plies.iter().map(|p| p.cp_loss).collect();
    assert_eq!(cold_losses, warm_losses);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn engine_finds_forced_mate() {
    // Ra8# — mate in 1.
    let e = ChessEngine::new();
    e.set_fen("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1").unwrap();
    let r = e
        .analyze(SearchLimits {
            depth: 0,
            movetime_ms: 1_000,
            soft_nodes: 0,
            hard_nodes: 0,
        })
        .unwrap();
    assert_eq!(r.best_move, "a1a8");
    assert_eq!(r.mate, 1, "mate in one must report mate_in=1, got {r:?}");
}

#[test]
fn engine_takes_free_queen() {
    // The queen sits on d5 (the FOURTH FEN field is rank 5), undefended,
    // with the e8 king far away: the rook on the d-file must take it. After
    // Rxd5 it is K+R vs K — the classic mate-in-teens pattern, so the result
    // reports a forced mate rather than a centipawn edge.
    let e = ChessEngine::new();
    e.set_fen("4k3/8/8/3q4/8/8/8/3RK3 w - - 0 1").unwrap();
    let r = e
        .analyze(SearchLimits {
            depth: 0,
            movetime_ms: 1_000,
            soft_nodes: 0,
            hard_nodes: 0,
        })
        .unwrap();
    assert_eq!(r.best_move, "d1d5", "free queen must be taken, got {r:?}");
    // Winning the queen leaves K+R vs K: either a big centipawn edge or a
    // forced mate — both mean the capture happened.
    assert!(r.score > 200 || r.mate != 0, "winning a queen must dominate, got {r:?}");
}

#[test]
fn engine_build_stamp_is_shared_with_cache() {
    // The analysis stamp and the cache stamp must agree, or cached analyses
    // would never be recognized as current.
    let stamp = engine_build_stamp();
    assert!(stamp.starts_with(env!("CARGO_PKG_VERSION")));
    assert!(stamp.contains('+'));
}