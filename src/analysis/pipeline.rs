//! Game analysis pipeline: SAN replay, per-ply loss computation,
//! classification, accuracy, and explanations.
//!
//! The pure logic ([`build_analysis`]) is decoupled from the engine: it takes
//! precomputed [`PositionEvaluation`]s, which keeps it fast and deterministic
//! under test. The FFI layer feeds it real engine evaluations.

use super::classification::{
    classify_move, wpa_accuracy_percent, win_percent, BRILLIANT_MATERIAL_SACRIFICE_CP,
    BRILLIANT_MIN_EVAL_ADVANTAGE_AFTER_CP, BRILLIANT_MIN_EVAL_BEFORE_CP,
    BRILLIANT_MIN_SECOND_BEST_MARGIN_CP, MoveClassification,
};
use super::explainer::{explain_best_move, explain_brilliant_move, ExplanationContext};
use super::material::delta_for_mover;
use super::pgn::normalize_san;
use crate::board::{Board, Move};
use crate::san::legal_moves_with_san;
use std::collections::HashMap;

const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// Mates are normalised to a ±`MATE_BASE`-scale centipawn value so loss
/// maths and classification bands work uniformly. A side delivering mate in
/// `n` moves scores +MATE_BASE+n; being mated in `n` scores -MATE_BASE-n.
pub const MATE_BASE: i32 = 9000;

/// Normalise an engine (score, mate distance) pair to a centipawn-like
/// scale. The mate distance is the signed number of moves (positive = side
/// to move mates), exactly as the shim reports it; 0 means "not a mate".
pub fn normalize_score(score_cp: i32, mate: i32) -> i32 {
    if mate > 0 {
        MATE_BASE + mate
    } else if mate < 0 {
        -MATE_BASE + mate
    } else {
        score_cp
    }
}

/// The engine's evaluation of one position.
#[derive(Debug, Clone)]
pub struct PositionEvaluation {
    /// Engine's best move, UCI notation (empty if no legal moves).
    pub best_uci: String,
    /// Engine's best move in SAN, when known.
    pub best_san: Option<String>,
    /// Best score in centipawns from the side-to-move's perspective
    /// (mates normalised).
    pub best_score_cp: i32,
    /// Completed search depth.
    pub depth: i32,
    /// Centipawns by which the best move beats the position's second-best
    /// move (best minus second-best). Filled by a restricted second search
    /// for brilliant-shaped positions only; `None` means the second-best
    /// was never searched, which disqualifies Brilliant (necessity cannot
    /// be shown). [`NO_ALTERNATIVE_MARGIN_CP`] marks a position whose best
    /// move is its only legal move.
    pub second_best_margin_cp: Option<i32>,
}

/// Margin recorded when the engine's best move is the position's only legal
/// move: there is no alternative, so necessity is trivially satisfied.
pub const NO_ALTERNATIVE_MARGIN_CP: i32 = i32::MAX;

/// A game move paired with its SAN.
#[derive(Debug, Clone)]
pub struct AnalyzedMove {
    pub uci: String,
    pub san: String,
}

/// Per-ply analysis result.
#[derive(Debug, Clone, uniffi::Record)]
pub struct MoveAssessment {
    /// 1-based ply index in the game (1 = White's first move).
    pub ply: u32,
    /// "w" or "b": who played this move.
    pub color: String,
    pub uci: String,
    pub san: String,
    /// Engine evaluation of the position *before* the move, centipawns from
    /// the mover's perspective (mates normalised).
    pub eval_before_cp: i32,
    /// Engine evaluation of the position *after* the move, from the mover's
    /// perspective (mates normalised).
    pub eval_after_cp: i32,
    /// Centipawns lost versus the engine's best.
    pub cp_loss: i32,
    pub classification: Option<MoveClassification>,
    /// Engine's best move at the position, if known.
    pub best_uci: Option<String>,
    pub best_san: Option<String>,
    /// Plain-language explanation of why the best move is best (filled for
    /// mistakes and blunders).
    pub explanation: Option<String>,
}

/// Full-game analysis.
#[derive(Debug, Clone, uniffi::Record)]
pub struct GameAnalysis {
    /// Analysis engine identity (version / per-position time), so stale
    /// analyses can be detected.
    pub engine_info: String,
    /// Unix milliseconds when the analysis ran.
    pub analyzed_at_ms: i64,
    /// Per-ply assessments, in order.
    pub plies: Vec<MoveAssessment>,
    /// Overall accuracy per side, in percent (None when no moves).
    /// Win-proportion based: the mean win probability each side threw away
    /// per judged move, mapped through [`wpa_accuracy_percent`].
    pub accuracy_white: Option<f64>,
    pub accuracy_black: Option<f64>,
    /// Classification counts per side, keyed by [`MoveClassification::as_str`].
    pub counts_white: HashMap<String, u32>,
    pub counts_black: HashMap<String, u32>,
    /// The game's most decisive moves, ranked by win-probability swing
    /// (biggest first). Inaccuracies, mistakes, blunders, and brilliants
    /// qualify; book moves and routine good moves never do.
    pub key_moments: Vec<KeyMoment>,
    /// 1-based ply of the first deviation from opening-book theory: the
    /// first move played OUT of book from a position the book covers.
    /// None when the game never reached theory or stayed in it throughout.
    pub theory_deviation_ply: Option<u32>,
}

/// One of the game's decisive moments, for "key moments" presentations.
#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyMoment {
    /// 1-based ply index in the game.
    pub ply: u32,
    /// The move's SAN.
    pub san: String,
    /// How the move was classified.
    pub classification: MoveClassification,
    /// Change in the MOVER's win probability, in percentage points (after
    /// minus before). Negative = the move cost win probability; a brilliant
    /// sacrifice typically shows a small positive swing (it was the only
    /// path to hold or improve the position).
    pub win_swing_pct: f64,
}

/// A key moment must move the win probability by at least this many
/// percentage points to make the list — below that, even a labelled
/// inaccuracy is noise. Brilliants always qualify.
const KEY_MOMENT_MIN_SWING_PCT: f64 = 5.0;

/// Cap on the key-moments list: enough to navigate a messy game, few enough
/// to stay a highlight reel.
const KEY_MOMENT_MAX: usize = 5;

/// Result of replaying SAN moves: UCI moves plus the position *before* each
/// move and the final position (`fens.count == moves.count + 1`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct ReplayResult {
    pub moves: Vec<String>,
    pub fens: Vec<String>,
    /// 1-based ply at which replay failed, if it did.
    pub failed_at_ply: Option<u32>,
    pub error_message: Option<String>,
}

/// Replay SAN moves into UCI moves + the position list using the engine's
/// own legal-move generation. `start_fen` of None/empty means the standard
/// start position.
pub fn replay_san(sans: &[String], start_fen: Option<&str>) -> ReplayResult {
    let fen = start_fen.filter(|f| !f.is_empty()).unwrap_or(STARTPOS);
    let mut board = match Board::from_fen(fen) {
        Ok(board) => board,
        Err(e) => {
            return ReplayResult {
                moves: vec![],
                fens: vec![],
                failed_at_ply: None,
                error_message: Some(format!("cannot load start position: {e}")),
            }
        }
    };

    let mut moves: Vec<String> = Vec::new();
    let mut fens: Vec<String> = vec![board.fen()];

    for (index, san) in sans.iter().enumerate() {
        let target = normalize_san(san);
        let legal = legal_moves_with_san(&board);
        match legal.iter().find(|(_, s)| normalize_san(s) == target) {
            Some((mv, _)) => {
                // The move came from the legal list, so make cannot fail.
                board.make(*mv).expect("legal move from legal_moves_with_san");
                moves.push(mv.to_uci());
                fens.push(board.fen());
            }
            None => {
                return ReplayResult {
                    moves,
                    fens,
                    failed_at_ply: Some((index + 1) as u32),
                    error_message: Some(format!("illegal or unrecognized move '{san}'")),
                }
            }
        }
    }

    ReplayResult {
        moves,
        fens,
        failed_at_ply: None,
        error_message: None,
    }
}

/// "w" or "b": side to move in a FEN. Defaults to white on malformed input.
fn side_to_move(fen: &str) -> &'static str {
    fen.split_whitespace()
        .nth(1)
        .map(|s| if s == "b" { "b" } else { "w" })
        .unwrap_or("w")
}

/// The cheap half of brilliant detection for one ply: the engine's best
/// move was played, it is quiet (not a capture, castle, or promotion), the
/// opponent actually takes a piece or more within the two-ply window (so
/// the sacrifice materialises), the mover is not already losing, and the
/// mover still stands clearly AHEAD after the opponent's best reply (a
/// real soundness cushion, not merely equality).
///
/// Necessity — the best move beating the second-best by a real margin — is
/// deliberately NOT checked here: it needs an extra restricted search the
/// FFI layer runs only for positions that pass this shape test (see
/// [`brilliant_candidate_positions`]).
fn brilliant_sacrifice_shape(
    moves: &[AnalyzedMove],
    fens: &[String],
    evals: &[PositionEvaluation],
    i: usize,
) -> bool {
    let before = &evals[i];
    // The played move must be the engine's best, and the best must exist.
    if before.best_uci.is_empty() || moves[i].uci != before.best_uci {
        return false;
    }
    let san = &moves[i].san;
    let quiet = !san.contains('x') && san != "O-O" && san != "O-O-O" && !san.contains('=');
    if !quiet {
        return false;
    }
    // Sacrifices only materialise after the opponent's capture, hence the
    // two-ply material window.
    if i + 2 >= fens.len() {
        return false;
    }
    let Some(delta) = delta_for_mover(&fens[i], &fens[i + 2]) else {
        return false;
    };
    delta <= -BRILLIANT_MATERIAL_SACRIFICE_CP
        // The sacrificer must not already be losing...
        && before.best_score_cp >= BRILLIANT_MIN_EVAL_BEFORE_CP
        // ...and the sacrifice must leave a soundness cushion: after the
        // opponent's best reply the mover is still clearly ahead.
        && -evals[i + 1].best_score_cp >= BRILLIANT_MIN_EVAL_ADVANTAGE_AFTER_CP
}

/// Ply indices whose engine-best move has the brilliant SHAPE (quiet piece
/// sacrifice, sound after best reply). The FFI layer runs the restricted
/// second-best search for exactly these positions and records the margin on
/// each evaluation; [`build_analysis`] then applies the necessity check.
pub fn brilliant_candidate_positions(
    moves: &[AnalyzedMove],
    fens: &[String],
    evals: &[PositionEvaluation],
) -> Vec<usize> {
    (0..moves.len())
        .filter(|&i| brilliant_sacrifice_shape(moves, fens, evals, i))
        .collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Build the full analysis from precomputed per-position evaluations.
///
/// `fens` must contain one position per ply plus the final position
/// (`fens.len() == moves.len() + 1`), as produced by [`replay_san`].
pub fn build_analysis(
    moves: &[AnalyzedMove],
    fens: &[String],
    evals: &[PositionEvaluation],
    engine_info: &str,
) -> GameAnalysis {
    assert_eq!(
        fens.len(),
        moves.len() + 1,
        "fens must cover every ply plus the final position"
    );
    assert_eq!(evals.len(), fens.len(), "one evaluation per position");

    let mut plies: Vec<MoveAssessment> = Vec::with_capacity(moves.len());

    for i in 0..moves.len() {
        let mover = side_to_move(&fens[i]);
        let before = &evals[i];
        let after = &evals[i + 1];

        // Value of the position before the move (mover's perspective), and
        // the value after it: the opponent's best at the next position,
        // flipped. Mates are already normalised, so the arithmetic is uniform.
        let eval_before_cp = before.best_score_cp;
        let eval_after_cp = -after.best_score_cp;
        let loss_cp = eval_before_cp - eval_after_cp;

        let is_best = !before.best_uci.is_empty() && moves[i].uci == before.best_uci;

        // Brilliant approximation: the engine's best move is a quiet piece
        // sacrifice that stays clearly sound (brilliant_sacrifice_shape),
        // AND the sacrifice was NECESSARY: the position's second-best move
        // trails the best by a real margin, so no safe alternative came
        // close. The margin comes from a restricted second search the FFI
        // layer runs only for brilliant-shaped positions; without it
        // (None) necessity cannot be shown and the move stays Best.
        let mut brilliant_candidate = false;
        if brilliant_sacrifice_shape(moves, &fens, &evals, i) {
            brilliant_candidate = before
                .second_best_margin_cp
                .is_some_and(|margin| margin >= BRILLIANT_MIN_SECOND_BEST_MARGIN_CP);
        }

        // Opening-theory moves carry the Book label instead of a quality
        // judgement, like chess.com; theory is not judged on merit.
        let is_book = super::book::is_book_move(&fens[i], &moves[i].uci);
        let classification = if is_book {
            MoveClassification::Book
        } else {
            classify_move(loss_cp, is_best, brilliant_candidate, eval_before_cp, eval_after_cp)
        };

        // Precompute explanations for the moves a reviewer would want to
        // revisit (inaccuracies, mistakes, and blunders with a known best
        // move; clients may pause on any of them for practice), plus a
        // celebration-grade one for brilliant moves.
        let mut explanation = None;
        if classification == MoveClassification::Brilliant {
            if let Some(best_san) = &before.best_san {
                explanation = Some(explain_brilliant_move(best_san));
            }
        } else if matches!(
            classification,
            MoveClassification::Inaccuracy
                | MoveClassification::Mistake
                | MoveClassification::Blunder
        ) {
            if let Some(best_san) = &before.best_san {
                // A concrete tactical fact (winning capture, fork, pin,
                // skewer, rescue, outpost, open file) about the best move,
                // when the geometry is there.
                let tactic = if before.best_uci.is_empty() {
                    None
                } else {
                    Board::from_fen(&fens[i])
                        .ok()
                        .and_then(|board| Move::from_uci(&before.best_uci).and_then(|mv| {
                            super::tactics::tactic_phrase(&board, &mv)
                        }))
                };
                // The tactical problem with the played move: the refutation
                // it allows, or the piece it leaves hanging.
                let played_problem = Board::from_fen(&fens[i]).ok().and_then(|board| {
                    Move::from_uci(&moves[i].uci)
                        .and_then(|mv| super::tactics::played_move_problem(&board, &mv))
                });
                explanation = Some(explain_best_move(&ExplanationContext {
                    best_san: best_san.clone(),
                    eval_best_cp: eval_before_cp,
                    eval_played_cp: Some(eval_after_cp),
                    ply: (i + 1) as u32,
                    played_san: moves[i].san.clone(),
                    // Material change caused by the played move, so the
                    // explanation can say plainly when it gave material away.
                    played_material_delta: delta_for_mover(&fens[i], &fens[i + 1]),
                    tactic,
                    played_problem,
                    // The opponent's best reply after the played move, for
                    // the tail sentence's "and X+ comes with check" clause.
                    reply_san: evals[i + 1].best_san.clone(),
                    mover_is_white: mover == "w",
                }));
            }
        } else if classification == MoveClassification::Best {
            // Best moves get an explanation too, so the spoken "Great Find"
            // can say WHY the move is best. No played-move tail: nothing was
            // played wrong, and the move's own eval gap is not a loss.
            if let Some(best_san) = &before.best_san {
                let tactic = if before.best_uci.is_empty() {
                    None
                } else {
                    Board::from_fen(&fens[i])
                        .ok()
                        .and_then(|board| Move::from_uci(&before.best_uci).and_then(|mv| {
                            super::tactics::tactic_phrase(&board, &mv)
                        }))
                };
                explanation = Some(explain_best_move(&ExplanationContext {
                    best_san: best_san.clone(),
                    eval_best_cp: eval_before_cp,
                    eval_played_cp: None,
                    ply: (i + 1) as u32,
                    played_san: moves[i].san.clone(),
                    played_material_delta: None,
                    tactic,
                    played_problem: None,
                    reply_san: None,
                    mover_is_white: mover == "w",
                }));
            }
        }

        plies.push(MoveAssessment {
            ply: (i + 1) as u32,
            color: mover.to_string(),
            uci: moves[i].uci.clone(),
            san: moves[i].san.clone(),
            eval_before_cp,
            eval_after_cp,
            cp_loss: loss_cp,
            classification: Some(classification),
            best_uci: if before.best_uci.is_empty() {
                None
            } else {
                Some(before.best_uci.clone())
            },
            best_san: before.best_san.clone(),
            explanation,
        });
    }

    // Accuracy and classification counts per side.
    let mut counts_white: HashMap<String, u32> = HashMap::new();
    let mut counts_black: HashMap<String, u32> = HashMap::new();
    let mut losses_w: Vec<f64> = Vec::new();
    let mut losses_b: Vec<f64> = Vec::new();
    for ply in &plies {
        let counts = if ply.color == "w" {
            &mut counts_white
        } else {
            &mut counts_black
        };
        if let Some(classification) = ply.classification {
            *counts.entry(classification.as_str().to_string()).or_insert(0) += 1;
        }
        // Book moves are excluded from accuracy, like chess.com: the player
        // is being measured on the decisions that are actually theirs.
        if ply.classification == Some(MoveClassification::Book) {
            continue;
        }
        // Win-proportion loss: the share of win probability this move
        // threw away (0..1). This is the loss that matters — chess.com's
        // accuracy is win-proportion based, and so is this.
        let wpa_loss =
            ((win_percent(ply.eval_before_cp) - win_percent(ply.eval_after_cp)) / 100.0).max(0.0);
        if ply.color == "w" {
            losses_w.push(wpa_loss);
        } else {
            losses_b.push(wpa_loss);
        }
    }
    let accuracy = |losses: &[f64]| -> Option<f64> {
        if losses.is_empty() {
            return None;
        }
        Some(wpa_accuracy_percent(
            losses.iter().sum::<f64>() / losses.len() as f64,
        ))
    };

    // Key moments: the judged moves that swung the game, biggest swing
    // first. Win-probability swing (not raw centipawns) is what makes a
    // moment decisive: a 300cp slip from a locked +0.1 is noise; a 60cp
    // slip from 80% to 25% is the game.
    let mut key_moments: Vec<KeyMoment> = plies
        .iter()
        .filter_map(|ply| {
            let classification = match ply.classification {
                Some(c)
                    if matches!(
                        c,
                        MoveClassification::Inaccuracy
                            | MoveClassification::Mistake
                            | MoveClassification::Blunder
                            | MoveClassification::Brilliant
                    ) =>
                c,
                _ => return None,
            };
            let win_swing_pct = win_percent(ply.eval_after_cp) - win_percent(ply.eval_before_cp);
            if win_swing_pct.abs() < KEY_MOMENT_MIN_SWING_PCT
                && classification != MoveClassification::Brilliant
            {
                return None;
            }
            Some(KeyMoment {
                ply: ply.ply,
                san: ply.san.clone(),
                classification,
                win_swing_pct,
            })
        })
        .collect();
    key_moments.sort_by(|a, b| {
        b.win_swing_pct
            .abs()
            .partial_cmp(&a.win_swing_pct.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.ply.cmp(&b.ply))
    });
    key_moments.truncate(KEY_MOMENT_MAX);

    // The "left theory" moment: the first move played out of book from a
    // position the book covers. Positions outside the book entirely are not
    // deviations — nothing was being followed there.
    let theory_deviation_ply = plies.iter().find_map(|ply| {
        let out_of_book = ply.classification != Some(MoveClassification::Book);
        let was_theory = super::book::is_book_position(&fens[(ply.ply - 1) as usize]);
        (out_of_book && was_theory).then_some(ply.ply)
    });

    GameAnalysis {
        engine_info: engine_info.to_string(),
        analyzed_at_ms: now_ms(),
        plies,
        accuracy_white: accuracy(&losses_w),
        accuracy_black: accuracy(&losses_b),
        counts_white,
        counts_black,
        key_moments,
        theory_deviation_ply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(best_uci: &str, score: i32) -> PositionEvaluation {
        PositionEvaluation {
            best_uci: best_uci.into(),
            best_san: None,
            best_score_cp: score,
            depth: 10,
            second_best_margin_cp: None,
        }
    }

    fn scripted_moves() -> (Vec<AnalyzedMove>, Vec<String>) {
        (
            vec![
                AnalyzedMove { uci: "e2e4".into(), san: "e4".into() },
                AnalyzedMove { uci: "e7e5".into(), san: "e5".into() },
            ],
            vec!["f0 w - - 0 1".into(), "f1 b - - 0 1".into(), "f2 w - - 0 1".into()],
        )
    }

    #[test]
    fn loss_computation_and_classification() {
        let (moves, fens) = scripted_moves();
        let evals = vec![
            // White best +50 (e4 best). Black best +20 (e5 best). White -10.
            ev("e2e4", 50),
            ev("e7e5", 20),
            ev("x", -10),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");

        assert_eq!(analysis.plies.len(), 2);
        // White: before +50; after black's best (+20 for black), white's
        // value is -20 -> loss 70, and e4 was white's best.
        assert_eq!(analysis.plies[0].eval_before_cp, 50);
        assert_eq!(analysis.plies[0].eval_after_cp, -20);
        assert_eq!(analysis.plies[0].cp_loss, 70);
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Best)
        );
        // Black: before +20; after white's best (-10 for white), black's
        // value is +10 -> loss 10, and e5 was black's best.
        assert_eq!(analysis.plies[1].cp_loss, 10);
        assert_eq!(
            analysis.plies[1].classification,
            Some(MoveClassification::Best)
        );
        assert_eq!(analysis.plies[1].color, "b");
    }

    #[test]
    fn non_best_move_losses() {
        let (moves, fens) = scripted_moves();
        let evals = vec![
            // White's best was +50 but the played e4 only leaves -251 for
            // white (black best +251 at f1) -> loss 301 -> blunder band.
            PositionEvaluation {
                best_uci: "d2d4".into(),
                best_san: Some("d4".into()),
                best_score_cp: 50,
                depth: 10,
                second_best_margin_cp: None,
            },
            ev("x", 251),
            ev("x", 0),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Blunder)
        );
        let explanation = analysis.plies[0].explanation.clone().unwrap();
        // SAN keeps its notationally correct case.
        assert!(explanation.contains("d4"), "{explanation}");
    }

    #[test]
    fn book_moves_are_labeled_and_excluded_from_accuracy() {
        // 1.e4 e5 are book moves; 2.g4 is a wild deviation.
        let moves = vec![
            AnalyzedMove { uci: "e2e4".into(), san: "e4".into() },
            AnalyzedMove { uci: "e7e5".into(), san: "e5".into() },
            AnalyzedMove { uci: "g2g4".into(), san: "g4".into() },
        ];
        // FENs match replay_san's output: Stockfish records the en passant
        // square only when an ep capture is legal, so these double-push
        // positions carry "-" (and so does the book, replayed the same way).
        let fens = vec![
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".into(),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".into(),
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/6P1/PPPPP2P/RNBQKBNR b KQkq - 0 2".into(),
        ];
        let evals = vec![
            ev("x", 20),
            ev("x", 20),
            ev("x", 50),
            ev("x", 400), // white's deviation drops the eval to -400: a blunder
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(analysis.plies[0].classification, Some(MoveClassification::Book));
        assert_eq!(analysis.plies[1].classification, Some(MoveClassification::Book));
        // The deviation is judged on merit, not excused as theory.
        assert_eq!(analysis.plies[2].classification, Some(MoveClassification::Blunder));
        // Book moves carry no explanation.
        assert!(analysis.plies[0].explanation.is_none());
        // Book moves are counted but excluded from accuracy: white's
        // accuracy reflects the single blunder alone.
        assert_eq!(analysis.counts_white.get("book"), Some(&1));
        let white = analysis.accuracy_white.expect("accuracy");
        assert!(white < 50.0, "accuracy {white} suggests book moves leaked in");
    }

    #[test]
    fn mate_scores_normalize_and_classify() {
        let (moves, fens) = scripted_moves();
        let evals = vec![
            // White can mate in 1 (+9001 normalised) but plays a quiet move
            // leaving only +30 -> huge loss -> blunder, with mate phrasing.
            PositionEvaluation {
                best_uci: "qh5".into(),
                best_san: Some("Qxf7#".into()),
                best_score_cp: 9001,
                depth: 10,
                second_best_margin_cp: None,
            },
            ev("x", -30),
            ev("x", 0),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Blunder)
        );
        let explanation = analysis.plies[0].explanation.clone().unwrap();
        assert!(explanation.contains("checkmate"), "{explanation}");
    }

    #[test]
    fn accuracy_averaging() {
        let (moves, fens) = scripted_moves();
        let evals = vec![ev("e2e4", 10), ev("e7e5", -10), ev("x", 10)];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        // Both sides lost 0 cp -> 100% accuracy each.
        assert!((analysis.accuracy_white.unwrap() - 100.0).abs() < 1e-9);
        assert!((analysis.accuracy_black.unwrap() - 100.0).abs() < 1e-9);
        assert_eq!(analysis.counts_white.get("best"), Some(&1));
        assert_eq!(analysis.counts_black.get("best"), Some(&1));
    }

    #[test]
    fn brilliant_classification_via_sacrifice() {
        // White plays a quiet best move (Nf3); black then captures the
        // knight on e4 — a full piece, well past the 300cp sacrifice bar.
        // The scripted evals say the sacrifice leaves White a soundness
        // cushion, and the scripted second-best margin says the sacrifice
        // was necessary. The two-ply material window needs the opponent's
        // reply, so the game has a second move after the sacrifice.
        let moves = vec![
            AnalyzedMove { uci: "g1f3".into(), san: "Nf3".into() },
            AnalyzedMove { uci: "d5e4".into(), san: "dxe4".into() },
        ];
        // The fixtures encode the material story by totals: between
        // fens[0] and fens[2] White is net one knight down (the g1 square
        // empties; the e4 knight re-appears on f3). The original fixtures
        // used 8 pawns with 3 knights — an impossible position Stockfish
        // rejects (its promotion-eligibility check caps extra pieces at
        // 8 - pawn_count), so they became 7-pawn positions here.
        let fens = vec![
            "rnbqkbnr/pp3ppp/8/3p4/4N3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
            "rnbqkbnr/pp3ppp/8/3p4/4N3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2".into(),
            "rnbqkbnr/pp3ppp/8/8/3p4/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 3".into(),
        ];
        let evals = vec![
            PositionEvaluation {
                best_uci: "g1f3".into(),
                best_san: Some("Nf3".into()),
                best_score_cp: 20,
                depth: 10,
                // The sacrifice was necessary: the second-best move trails
                // by well past the 100cp necessity margin.
                second_best_margin_cp: Some(150),
            },
            ev("x", -30), // black's best reply still leaves White 30cp ahead: sound
            ev("x", 5),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Brilliant)
        );
        // Brilliant moves carry a celebration-grade explanation describing
        // the sound sacrifice.
        let explanation = analysis.plies[0].explanation.as_deref().unwrap_or("");
        assert!(explanation.contains("sound sacrifice"), "{explanation}");
        assert!(explanation.contains("Nf3"), "{explanation}");
    }

    #[test]
    fn brilliant_requires_necessity_and_soundness() {
        // Same piece sacrifice as the brilliant test, but the alternatives:
        // (a) a second-best move within the 100cp necessity margin — the
        //     sacrifice was a preference, so Best; (b) no second-best search
        //     at all — necessity cannot be shown, so Best; (c) the sacrifice
        //     only EQUALISES after the opponent's best reply — no soundness
        //     cushion, so Best.
        let moves = vec![
            AnalyzedMove { uci: "g1f3".into(), san: "Nf3".into() },
            AnalyzedMove { uci: "d5e4".into(), san: "dxe4".into() },
        ];
        let fens = vec![
            "rnbqkbnr/pp3ppp/8/3p4/4N3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
            "rnbqkbnr/pp3ppp/8/3p4/4N3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2".into(),
            "rnbqkbnr/pp3ppp/8/8/3p4/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 3".into(),
        ];
        let with_margin = |margin: Option<i32>, reply_score: i32| vec![
            PositionEvaluation {
                best_uci: "g1f3".into(),
                best_san: Some("Nf3".into()),
                best_score_cp: 20,
                depth: 10,
                second_best_margin_cp: margin,
            },
            ev("x", reply_score),
            ev("x", 5),
        ];

        // A safe alternative sits 50cp behind the sacrifice: not necessary.
        let analysis = build_analysis(&moves, &fens, &with_margin(Some(50), -30), "test");
        assert_eq!(analysis.plies[0].classification, Some(MoveClassification::Best));

        // The second-best search never ran (e.g. served from the position
        // cache): necessity cannot be demonstrated.
        let analysis = build_analysis(&moves, &fens, &with_margin(None, -30), "test");
        assert_eq!(analysis.plies[0].classification, Some(MoveClassification::Best));

        // Necessary and material-wise a real sacrifice, but the sacrifice
        // only equalises after best play: no soundness cushion.
        let analysis = build_analysis(&moves, &fens, &with_margin(Some(150), 0), "test");
        assert_eq!(analysis.plies[0].classification, Some(MoveClassification::Best));

        // Sanity: the same fixture with margin >= 100, a cushion, IS
        // brilliant — the three failures above are each load-bearing.
        let analysis = build_analysis(&moves, &fens, &with_margin(Some(100), -20), "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Brilliant)
        );
    }

    #[test]
    fn a_free_pawn_is_not_brilliant() {
        // The same quiet best move, but the opponent merely snipes an
        // undefended pawn (-100, below the 150cp sacrifice bar), and still
        // gets a small edge afterwards: no brilliant.
        let moves = vec![
            AnalyzedMove { uci: "g1f3".into(), san: "Nf3".into() },
            AnalyzedMove { uci: "d5e4".into(), san: "dxe4".into() },
        ];
        let fens = vec![
            "rnbqkbnr/ppp2ppp/8/3pp3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
            "rnbqkbnr/ppp2ppp/8/3pp3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2".into(),
            "rnbqkbnr/ppp2ppp/8/4p3/4p3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 3".into(),
        ];
        let evals = vec![
            PositionEvaluation {
                best_uci: "g1f3".into(),
                best_san: Some("Nf3".into()),
                best_score_cp: 20,
                depth: 10,
                second_best_margin_cp: Some(150),
            },
            ev("x", 30), // the pawn grab leaves the opponent slightly better
            ev("x", 5),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_ne!(
            analysis.plies[0].classification,
            Some(MoveClassification::Brilliant)
        );
    }

    #[test]
    fn best_moves_explain_themselves_without_a_loss_tail() {
        let (moves, fens) = scripted_moves();
        // The explanations need the best move's SAN, which the ev() helper
        // leaves unset; build the entries explicitly.
        let evals = vec![
            PositionEvaluation {
                best_uci: "e2e4".into(),
                best_san: Some("e4".into()),
                best_score_cp: 30,
                depth: 10,
                second_best_margin_cp: None,
            },
            PositionEvaluation {
                best_uci: "e7e5".into(),
                best_san: Some("e5".into()),
                best_score_cp: 25,
                depth: 10,
                second_best_margin_cp: None,
            },
            ev("x", 25),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(analysis.plies[0].classification, Some(MoveClassification::Best));
        let explanation = analysis.plies[0].explanation.as_deref().unwrap_or("");
        assert!(explanation.contains("The best move is e4"), "{explanation}");
        // A best move has no wrong-move tail sentence.
        assert!(!explanation.contains("slip away"), "{explanation}");
        assert!(!explanation.contains("too costly"), "{explanation}");
        assert!(!explanation.contains("gave material away"), "{explanation}");
    }

    #[test]
    fn key_moments_rank_by_win_swing_not_centipawns() {
        // One eval chain per position: evals[i+1] is the position after
        // move i. White opens with a 20cp slip from equality (Excellent —
        // noise, never a candidate); Black then blunders from a +20cp
        // position into -400cp down. The blunder's win-probability swing
        // (~25 points) is what makes it THE key moment.
        let moves = vec![
            AnalyzedMove { uci: "a2a3".into(), san: "a3".into() },
            AnalyzedMove { uci: "b2b3".into(), san: "b3".into() },
        ];
        let fens = vec![
            "f0 w - - 0 1".into(),
            "f1 b - - 0 1".into(),
            "f2 w - - 0 1".into(),
        ];
        let evals = vec![
            ev("x", 0),   // equal before White's move
            ev("x", 20),  // after a3: Black stands +20 (White lost 20cp)
            ev("x", 400), // after b3: White is +400 (Black's blunder)
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Excellent)
        );
        assert_eq!(
            analysis.plies[1].classification,
            Some(MoveClassification::Blunder)
        );
        let moments = &analysis.key_moments;
        assert_eq!(moments.len(), 1, "the 20cp slip is noise: {moments:?}");
        assert_eq!(moments[0].ply, 2);
        assert_eq!(moments[0].classification, MoveClassification::Blunder);
        assert!(moments[0].win_swing_pct < -20.0, "{:?}", moments[0]);
    }

    #[test]
    fn key_moments_need_a_swing_not_just_a_label() {
        // White throws a +400 game away (-350 after the move): a blunder AND
        // a ~55-point win swing — the game's key moment. Black's reply is an
        // Inaccuracy (71cp loss, past the classification band) but from a
        // commanding position its win swing is under the 5-point noise floor,
        // so a labelled move still stays off the list.
        let moves = vec![
            AnalyzedMove { uci: "a2a3".into(), san: "a3".into() },
            AnalyzedMove { uci: "b2b3".into(), san: "b3".into() },
        ];
        let fens = vec![
            "f0 w - - 0 1".into(),
            "f1 b - - 0 1".into(),
            "f2 w - - 0 1".into(),
        ];
        let evals = vec![
            ev("x", 400),  // White is winning before move 1
            ev("x", 350),  // after a3 (-350 for White): Black stands +350
            ev("x", -279), // after b3: Black lost 71cp, still +279
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Blunder)
        );
        assert_eq!(
            analysis.plies[1].classification,
            Some(MoveClassification::Inaccuracy)
        );
        assert_eq!(analysis.key_moments.len(), 1);
        assert_eq!(analysis.key_moments[0].ply, 1);
        assert_eq!(
            analysis.key_moments[0].classification,
            MoveClassification::Blunder
        );
        assert!(analysis.key_moments[0].win_swing_pct < -40.0);
    }

    #[test]
    fn theory_deviation_is_the_first_move_out_of_book() {
        // 1.e4 e5 are book; 2.g4 is played from a theory position but is not
        // a book move: the deviation is ply 3. Real start-position FENs so
        // the book's position keys match.
        let moves = vec![
            AnalyzedMove { uci: "e2e4".into(), san: "e4".into() },
            AnalyzedMove { uci: "e7e5".into(), san: "e5".into() },
            AnalyzedMove { uci: "g2g4".into(), san: "g4".into() },
        ];
        let fens = vec![
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".into(),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1".into(),
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/6P1/PPPPP2P/RNBQKBNR b KQkq - 0 2".into(),
        ];
        let evals = vec![
            ev("x", 20),
            ev("x", 20),
            ev("x", 50),
            ev("x", 400),
        ];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(
            analysis.plies[0].classification,
            Some(MoveClassification::Book)
        );
        assert_eq!(analysis.theory_deviation_ply, Some(3));
    }

    #[test]
    fn no_deviation_when_the_game_never_reaches_theory() {
        // Fake positions the book has never seen: nothing is a deviation.
        let (moves, fens) = scripted_moves();
        let evals = vec![ev("x", 20), ev("x", 20), ev("x", 5)];
        let analysis = build_analysis(&moves, &fens, &evals, "test");
        assert_eq!(analysis.theory_deviation_ply, None);
    }

    #[test]
    fn mate_normalization() {
        assert_eq!(normalize_score(0, 3), 9003);
        assert_eq!(normalize_score(0, -2), -9002);
        assert_eq!(normalize_score(42, 0), 42);
    }

    #[test]
    fn replays_san_on_real_boards() {
        let sans: Vec<String> = ["e4", "e5", "Nf3"].iter().map(|s| s.to_string()).collect();
        let result = replay_san(&sans, None);
        assert!(result.error_message.is_none(), "{:?}", result.error_message);
        assert_eq!(result.moves, ["e2e4", "e7e5", "g1f3"]);
        assert_eq!(result.fens.len(), 4);

        // Check/mate annotations normalise away ("Qxf7#" matches "Qxf7"),
        // so an annotated legal move still replays; a genuinely illegal move
        // fails at its ply.
        let sans: Vec<String> = ["e4", "e5", "Qd3"].iter().map(|s| s.to_string()).collect();
        let result = replay_san(&sans, None);
        assert_eq!(result.failed_at_ply, Some(3));
        assert!(result.error_message.unwrap().contains("Qd3"));
    }
}