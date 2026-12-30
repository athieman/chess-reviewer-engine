//! chess.com-style move classification.
//!
//! The exact bands chess.com uses are not public; these approximate them from
//! centipawn loss (and win-probability swings), in the same spirit as the
//! classifications lichess and chess.com display.

/// Move quality classification.
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MoveClassification {
    /// A mainline opening-theory move (see [`super::book`]); not judged on
    /// its merit, exactly like chess.com's "Book" label.
    Book,
    Brilliant,
    Best,
    Excellent,
    Good,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl MoveClassification {
    /// Stable lowercase key used in analysis count maps.
    pub fn as_str(&self) -> &'static str {
        match self {
            MoveClassification::Book => "book",
            MoveClassification::Brilliant => "brilliant",
            MoveClassification::Best => "best",
            MoveClassification::Excellent => "excellent",
            MoveClassification::Good => "good",
            MoveClassification::Inaccuracy => "inaccuracy",
            MoveClassification::Mistake => "mistake",
            MoveClassification::Blunder => "blunder",
        }
    }
}

/// Classification thresholds in centipawns of loss, ordered from best.
pub const EXCELLENT_MAX_CP_LOSS: i32 = 30;
pub const GOOD_MAX_CP_LOSS: i32 = 70;
pub const INACCURACY_MAX_CP_LOSS: i32 = 150;
pub const MISTAKE_MAX_CP_LOSS: i32 = 300;

/// A quiet best move must give up at least this much material (by FEN
/// comparison) to count as "brilliant-like". 300 is a full minor piece:
/// an exchange sacrifice (rook for a minor, roughly 170-200) no longer
/// clears the bar, only genuine piece/game sacrifices do — matching
/// chess.com, where brilliants are rare and almost always real sacrifices.
pub const BRILLIANT_MATERIAL_SACRIFICE_CP: i32 = 300;
/// The position must not be worse than this (from the sacrificer's
/// perspective) for a material-giving quiet best move to count as "brilliant".
pub const BRILLIANT_MIN_EVAL_BEFORE_CP: i32 = -50;
/// After the sacrifice, the mover must still stand at least this much AHEAD
/// (from the mover's perspective) against the opponent's best reply: the
/// sacrifice must leave a real soundness cushion, not merely stay even. A
/// sacrifice that only draws or equalises after best play is not brilliant.
pub const BRILLIANT_MIN_EVAL_ADVANTAGE_AFTER_CP: i32 = 20;
/// Necessity margin: the engine's best move must beat the position's
/// second-best move by at least this much (centipawns) for the sacrifice to
/// count as brilliant. Chess.com's brilliant demands the sacrifice was the
/// only viable path; when an alternative sits within 100cp of the best,
/// the sacrifice was a preference, not a necessity, and the move is Best.
pub const BRILLIANT_MIN_SECOND_BEST_MARGIN_CP: i32 = 100;

/// Losing a clearly winning position (>= this) and landing in a clearly
/// losing one (<= this) is a blunder regardless of the raw loss size.
pub const WIN_LOSS_SWING_FROM_CP: i32 = 200;
pub const WIN_LOSS_SWING_TO_CP: i32 = -200;

/// A move that leaves the mover still clearly winning (evaluation after the
/// move >= this) cannot be a blunder: it caps at Mistake. The win share
/// saturates at this level — a "blunder" label there contradicts the 100%
/// win chance shown everywhere else — so the raw-loss band alone must not
/// cry blunder while the position is still commanding.
pub const STILL_WINNING_EVAL_AFTER_CP: i32 = 200;

/// Classify a played move from its centipawn loss and context.
///
/// - `loss_cp`: centipawns lost versus the engine's best evaluation.
/// - `is_engine_best`: the played move is the engine's top choice.
/// - `brilliant_candidate`: the engine's best move is quiet (no capture,
///   castling, or promotion) yet sacrifices a piece or more while staying
///   clearly sound, AND the position's second-best move is far enough behind
///   that the sacrifice was necessary rather than a preference. Computed by
///   the pipeline from the FENs and the second-best search.
/// - `eval_before_cp` / `eval_after_cp`: evaluation before the move and
///   after it, from the mover's perspective (win/loss swing detection).
pub fn classify_move(
    loss_cp: i32,
    is_engine_best: bool,
    brilliant_candidate: bool,
    eval_before_cp: i32,
    eval_after_cp: i32,
) -> MoveClassification {
    if is_engine_best {
        return if brilliant_candidate {
            MoveClassification::Brilliant
        } else {
            MoveClassification::Best
        };
    }
    // A collapse from clearly winning to clearly losing is a blunder even if
    // the raw centipawn loss is smaller than the threshold.
    if eval_before_cp >= WIN_LOSS_SWING_FROM_CP && eval_after_cp <= WIN_LOSS_SWING_TO_CP {
        return MoveClassification::Blunder;
    }
    match loss_cp {
        ..=EXCELLENT_MAX_CP_LOSS => MoveClassification::Excellent,
        ..=GOOD_MAX_CP_LOSS => MoveClassification::Good,
        ..=INACCURACY_MAX_CP_LOSS => MoveClassification::Inaccuracy,
        ..=MISTAKE_MAX_CP_LOSS => MoveClassification::Mistake,
        // A large loss from a huge advantage that SURVIVES the move caps at
        // Mistake: the position is still clearly winning, so "blunder"
        // would contradict the win share the UI displays.
        _ if eval_after_cp >= STILL_WINNING_EVAL_AFTER_CP => MoveClassification::Mistake,
        _ => MoveClassification::Blunder,
    }
}

/// Map a centipawn loss to a per-move accuracy percentage.
///
/// chess.com's accuracy formula is not public; this is a smooth, monotone
/// approximation in the same spirit (100% for perfect play, decaying with the
/// loss, asymptotically approaching 0 for enormous losses).
pub fn accuracy_percent(for_cp_loss: i32) -> f64 {
    let l = for_cp_loss.max(0) as f64;
    // 100 / (1 + (loss/250)^1.6): 0cp -> 100, 50 -> ~92.9, 100 -> ~81.3,
    // 200 -> ~59, 300 -> ~43.
    100.0 / (1.0 + (l / 250.0).powf(1.6))
}

/// Win percentage (0-100) for the side to move at a normalised engine
/// evaluation (centipawns, mates on the ±MATE_BASE scale). A smooth logistic
/// in the spirit of the win-probability charts everywhere else in the app:
/// +100cp ≈ 58%, +300cp ≈ 73%, a mate score reads as 100/0.
pub fn win_percent(eval_cp: i32) -> f64 {
    50.0 + 50.0 * (eval_cp as f64 / 600.0).tanh()
}

/// Per-side accuracy from win-proportion losses: the mean fraction of win
/// probability a side threw away per judged move (0 = perfect, 1 = threw
/// away the whole game on average). Like chess.com, the loss that MATTERS
/// is the win-probability loss — a 150cp slip from +8 reads as a smaller
/// error than the same slip from equality. chess.com's exact formula is not
/// public; this smooth monotone approximation lands a near-perfect game at
/// ~98, a solid game at ~90, and a blunder-strewn one in the 50s-60s.
pub fn wpa_accuracy_percent(mean_loss: f64) -> f64 {
    let l = mean_loss.max(0.0);
    100.0 / (1.0 + (l / 0.25).powf(1.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_bands() {
        // Engine-best moves.
        assert_eq!(classify_move(0, true, false, 0, 0), MoveClassification::Best);
        assert_eq!(
            classify_move(0, true, true, 0, 0),
            MoveClassification::Brilliant
        );
        // Loss bands (non-best moves).
        assert_eq!(classify_move(10, false, false, 0, 0), MoveClassification::Excellent);
        assert_eq!(classify_move(30, false, false, 0, 0), MoveClassification::Excellent);
        assert_eq!(classify_move(31, false, false, 0, 0), MoveClassification::Good);
        assert_eq!(classify_move(70, false, false, 0, 0), MoveClassification::Good);
        assert_eq!(
            classify_move(71, false, false, 0, 0),
            MoveClassification::Inaccuracy
        );
        assert_eq!(
            classify_move(150, false, false, 0, 0),
            MoveClassification::Inaccuracy
        );
        assert_eq!(classify_move(151, false, false, 0, 0), MoveClassification::Mistake);
        assert_eq!(classify_move(300, false, false, 0, 0), MoveClassification::Mistake);
        assert_eq!(classify_move(301, false, false, 0, 0), MoveClassification::Blunder);
    }

    #[test]
    fn a_blunder_must_lose_the_win() {
        // Enormous raw loss, but the position after the move is still
        // clearly winning: the win share reads ~100%, so "blunder" would
        // contradict it — the verdict caps at Mistake.
        assert_eq!(
            classify_move(450, false, false, 2100, 1650),
            MoveClassification::Mistake
        );
        // Mate-scale advantages survive the move too: never a blunder.
        assert_eq!(
            classify_move(8500, false, false, 9000, 8990),
            MoveClassification::Mistake
        );
        // The loss crosses out of the clearly-winning band: a real blunder.
        assert_eq!(
            classify_move(450, false, false, 500, 100),
            MoveClassification::Blunder
        );
        assert_eq!(
            classify_move(450, false, false, 250, -50),
            MoveClassification::Blunder
        );
    }

    #[test]
    fn win_loss_swing_is_blunder() {
        // Small-ish raw loss but a collapse from winning to losing.
        assert_eq!(
            classify_move(250, false, false, 250, -250),
            MoveClassification::Blunder
        );
        // Same loss without the swing stays a mistake.
        assert_eq!(
            classify_move(250, false, false, 100, -150),
            MoveClassification::Mistake
        );
    }

    #[test]
    fn accuracy_is_monotone_and_bounded() {
        let mut previous = 101.0;
        for loss in [0, 1, 10, 50, 100, 200, 500, 1000, 5000] {
            let acc = accuracy_percent(loss);
            assert!(acc <= previous);
            assert!(acc > 0.0);
            assert!(acc <= 100.0);
            previous = acc;
        }
        assert!((accuracy_percent(0) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn win_percent_is_monotone_and_bounded() {
        let mut previous = -1.0;
        for eval in [-9000, -500, -100, 0, 100, 300, 9000] {
            let w = win_percent(eval);
            assert!(w > previous);
            assert!((0.0..=100.0).contains(&w));
            previous = w;
        }
        assert!((win_percent(0) - 50.0).abs() < 1e-9);
        // A mate score reads as a won/lost game.
        assert!(win_percent(9000) > 99.9);
        assert!(win_percent(-9000) < 0.1);
    }

    #[test]
    fn wpa_accuracy_is_monotone_and_bounded() {
        let mut previous = 101.0;
        for loss in [0.0, 0.01, 0.04, 0.1, 0.2, 0.5, 1.0] {
            let acc = wpa_accuracy_percent(loss);
            assert!(acc <= previous);
            assert!(acc > 0.0);
            assert!(acc <= 100.0);
            previous = acc;
        }
        assert!((wpa_accuracy_percent(0.0) - 100.0).abs() < 1e-9);
        // Negative input clamps like the cp curve's.
        assert_eq!(wpa_accuracy_percent(-0.5), 100.0);
        // Landmarks quoted in the docs: near-perfect ~98, solid ~90.
        assert!(wpa_accuracy_percent(0.01) > 97.0);
        assert!((88.0..92.0).contains(&wpa_accuracy_percent(0.04)));
    }
}