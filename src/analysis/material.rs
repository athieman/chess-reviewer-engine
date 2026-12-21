//! Simple material accounting from FENs, used for the "brilliant"
//! (sacrifice-like) approximation.

use crate::board::{Board, Piece, PieceType, Side};

fn value(p: Piece) -> i32 {
    match p.kind {
        PieceType::Pawn => 100,
        PieceType::Knight => 320,
        PieceType::Bishop => 330,
        PieceType::Rook => 500,
        PieceType::Queen => 900,
        PieceType::King => 0,
    }
}

fn side_material(board: &Board, side: Side) -> i32 {
    board
        .squares_of(side)
        .iter()
        .filter_map(|&sq| board.piece_at(sq))
        .map(value)
        .sum()
}

/// Material change for the side to move in `before` caused by the position
/// transition to `after`, measured as the change in material *balance* from
/// the mover's perspective. A capture counts as a gain even though the
/// capturer's own material is unchanged (the opponent's drops).
/// Positive = the mover gained material. None if either FEN is unparseable.
pub fn delta_for_mover(before: &str, after: &str) -> Option<i32> {
    let b = Board::from_fen(before).ok()?;
    let a = Board::from_fen(after).ok()?;
    let mover = b.side();
    let opp = mover.opposite();
    let mover_change = side_material(&a, mover) - side_material(&b, mover);
    let opp_change = side_material(&b, opp) - side_material(&a, opp);
    Some(mover_change + opp_change)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_counts_as_gain() {
        // White captures a black pawn on d5: mover (white) gains 100.
        let before = "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq d6 0 2";
        let after = "rnbqkbnr/ppp1pppp/8/3P4/8/8/PPPP1PPP/RNBQKBNR b KQkq - 0 2";
        assert_eq!(delta_for_mover(before, after), Some(100));
    }

    #[test]
    fn promotion_gains() {
        let before = "4k3/P7/8/8/8/8/8/4K3 w - - 0 1";
        let after = "Q3k3/8/8/8/8/8/8/4K3 b - - 0 1";
        assert_eq!(delta_for_mover(before, after), Some(800));
    }

    #[test]
    fn black_capture_from_black_perspective() {
        // Black captures a white knight with the f6 knight (mover gains 320).
        let before = "rnbqkb1r/pppp1ppp/5n2/4p3/4N3/8/PPPPPPPP/RNBQKB1R b KQkq - 0 3";
        let after = "rnbqkb1r/pppp1ppp/8/4p3/4n3/8/PPPPPPPP/RNBQKB1R w KQkq - 0 3";
        assert_eq!(delta_for_mover(before, after), Some(320));
    }
}