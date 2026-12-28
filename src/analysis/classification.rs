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
/// comparison) to count as "brilliant-like". 150 rather than a pawn's worth:
/// an opponent sniping a free pawn is not a sacrifice, while an exchange
/// sacrifice (rook for a minor, roughly 170-180) and full piece sacrifices
/// all clear the bar. Brilliant should stay rare.
pub const BRILLIANT_MATERIAL_SACRIFICE_CP: i32 = 150;
/// The position must not be worse than this (from the sacrificer's
/// perspective) for a material-giving quiet best move to count as "brilliant".
pub const BRILLIANT_MIN_EVAL_BEFORE_CP: i32 = -50;
/// The opponent's best score after the sacrifice must stay at or below this
/// (from their perspective) for the sacrifice to count as sound: at most
/// even, never an edge.
pub const BRILLIANT_MAX_OPPONENT_GAIN_CP: i32 = 0;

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
///   castling, or promotion) yet sacrifices material while the position
///   stays sound — the sacrifice-like approximation of chess.com's
///   "Brilliant". Computed by the pipeline from the FENs.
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
}