//! Standard Algebraic Notation (SAN) rendering.
//!
//! SAN is needed both by the FFI layer (clients display moves in SAN) and by
//! the analysis pipeline (PGN games carry SAN moves that must be replayed
//! against the engine's UCI legal-move list).
//!
//! Stockfish speaks UCI only; SAN is derived here from the shim's legal-move
//! lists. Castling and en passant are *detected* from the move's geometry
//! (Stockfish's Move carries no flags): a two-file king move is a castle, and
//! a sideways pawn move to an empty square is an en passant capture.

use crate::board::{Board, Move, Piece, PieceType};

fn piece_letter(kind: PieceType) -> char {
    match kind {
        PieceType::Knight => 'N',
        PieceType::Bishop => 'B',
        PieceType::Rook => 'R',
        PieceType::Queen => 'Q',
        PieceType::King => 'K',
        // Pawn SAN carries no letter (only the origin file on captures), so
        // this arm is unreachable in practice; 'P' keeps the function total.
        PieceType::Pawn => 'P',
    }
}

/// Is this move a castle? A king moving two files.
fn is_castle(board: &Board, mv: &Move) -> bool {
    matches!(board.piece_at(mv.from), Some(Piece { kind: PieceType::King, .. }))
        && mv.from.file().abs_diff(mv.to.file()) == 2
}

/// Is this move an en passant capture? A sideways pawn move to an empty
/// square (a pawn can only change files by capturing).
fn is_ep(board: &Board, mv: &Move) -> bool {
    matches!(board.piece_at(mv.from), Some(Piece { kind: PieceType::Pawn, .. }))
        && mv.from.file() != mv.to.file()
        && board.piece_at(mv.to).is_none()
}

/// Render a move as Standard Algebraic Notation for the given position.
/// `legal` must be the full list of legal moves in that position; it drives
/// disambiguation. The check/mate suffix comes from the position after the
/// move (computed on a clone of the board).
pub fn san_of(board: &Board, mv: Move, legal: &[Move]) -> String {
    // Castling has its own notation regardless of the underlying squares.
    if is_castle(board, &mv) {
        return if mv.to.file() > mv.from.file() {
            "O-O".to_string()
        } else {
            "O-O-O".to_string()
        };
    }

    let piece = board.piece_at(mv.from).expect("legal move from an occupied square");
    let is_capture = board.piece_at(mv.to).is_some() || is_ep(board, &mv);
    let from_file = (b'a' + mv.from.file()) as char;
    let from_rank = (b'1' + mv.from.rank()) as char;

    let mut san = String::new();
    if piece.kind == PieceType::Pawn {
        if is_capture {
            san.push(from_file);
            san.push('x');
        }
    } else {
        san.push(piece_letter(piece.kind));
        // Disambiguate when another piece of the same type and color can
        // reach the same square: file first, then rank, then both. (Kings
        // can never be ambiguous; the check simply never fires for them.)
        let same = |other: &Move, same_file: bool, same_rank: bool| {
            *other != mv
                && other.to == mv.to
                && board.piece_at(other.from) == Some(piece)
                && (!same_file || other.from.file() == mv.from.file())
                && (!same_rank || other.from.rank() == mv.from.rank())
        };
        let ambiguous = legal.iter().any(|m| *m != mv && m.to == mv.to && board.piece_at(m.from) == Some(piece));
        if ambiguous {
            let same_file = legal.iter().any(|m| same(m, true, false));
            let same_rank = legal.iter().any(|m| same(m, false, true));
            if !same_file {
                san.push(from_file);
            } else if !same_rank {
                san.push(from_rank);
            } else {
                san.push(from_file);
                san.push(from_rank);
            }
        }
        if is_capture {
            san.push('x');
        }
    }

    san.push_str(&mv.to.name());
    if piece.kind == PieceType::Pawn {
        if let Some(promo) = mv.promotion {
            san.push('=');
            san.push(piece_letter(promo));
        }
    }

    // Check / checkmate suffix, from the position after the move.
    let mut child = board.clone_position();
    child.make(mv).expect("SAN of a legal move");
    let status = child.status();
    if status.checkmate {
        san.push('#');
    } else if status.in_check {
        san.push('+');
    }

    san
}

/// All legal moves in the position with their SAN strings.
pub fn legal_moves_with_san(board: &Board) -> Vec<(Move, String)> {
    let legal = board.legal_moves();
    legal.iter().map(|&mv| (mv, san_of(board, mv, &legal))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    fn san_map(fen: &str) -> BTreeMap<String, String> {
        let board = Board::from_fen(fen).unwrap();
        legal_moves_with_san(&board)
            .into_iter()
            .map(|(mv, san)| (mv.to_uci(), san))
            .collect()
    }

    #[test]
    fn san_startpos() {
        let m = san_map(STARTPOS);
        assert_eq!(m.len(), 20);
        assert_eq!(m["e2e4"], "e4");
        assert_eq!(m["d2d4"], "d4");
        assert_eq!(m["g1f3"], "Nf3");
        assert_eq!(m["b1c3"], "Nc3");
        assert_eq!(m["a2a4"], "a4");
        // SAN strings must be unique within a position.
        let mut sans: Vec<&String> = m.values().collect();
        sans.sort();
        sans.dedup();
        assert_eq!(sans.len(), 20);
    }

    #[test]
    fn san_capture_check_and_mate() {
        // Scholar's mate: Qxf7 is checkmate.
        let mut board = Board::from_fen(STARTPOS).unwrap();
        for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6"] {
            board.make(Move::from_uci(uci).unwrap()).unwrap();
        }
        assert_eq!(san_map(&board.fen())["h5f7"], "Qxf7#");

        // Simple check suffix.
        assert_eq!(san_map("7k/8/8/8/8/8/8/R5K1 w - - 0 1")["a1a8"], "Ra8+");

        // Back-rank mate.
        assert_eq!(san_map("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1")["a1a8"], "Ra8#");
    }

    #[test]
    fn san_castling_promotion_and_disambiguation() {
        // Kingside castling after 1.e4 e5 2.Nf3 Nf6 3.Bc4 Bc5.
        let mut board = Board::from_fen(STARTPOS).unwrap();
        for uci in ["e2e4", "e7e5", "g1f3", "g8f6", "f1c4", "f8c5"] {
            board.make(Move::from_uci(uci).unwrap()).unwrap();
        }
        assert_eq!(san_map(&board.fen())["e1g1"], "O-O");

        // Queenside castling.
        assert_eq!(
            san_map("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1")["e1c1"],
            "O-O-O"
        );

        // Promotion (the new queen on a8 also checks the king on e8).
        assert_eq!(san_map("4k3/P7/8/8/8/8/8/4K3 w - - 0 1")["a7a8q"], "a8=Q+");

        // Rank disambiguation: rooks on e8 and e1 both reach e5.
        let m3 = san_map("4R3/8/k7/8/8/8/8/4R1K1 w - - 0 1");
        assert_eq!(m3["e8e5"], "R8e5");
        assert_eq!(m3["e1e5"], "R1e5");

        // File disambiguation: knights on b3 and d3 both reach c1.
        let m4 = san_map("4k3/8/8/8/8/1N1N4/8/4K3 w - - 0 1");
        assert_eq!(m4["b3c1"], "Nbc1");
        assert_eq!(m4["d3c1"], "Ndc1");

        // En passant capture notation (the FEN must carry the ep square —
        // Stockfish only reports/accepts one when the capture is legal).
        let m5 = san_map("8/8/8/3pP3/8/8/8/4K2k w - d6 0 1");
        assert_eq!(m5["e5d6"], "exd6");
    }

    #[test]
    fn san_unique_in_tricky_position() {
        // Kiwipete: castling, ep, pins, promotions all present.
        let m = san_map("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1");
        let mut sans: Vec<&String> = m.values().collect();
        sans.sort();
        sans.dedup();
        assert_eq!(sans.len(), m.len());
        assert_eq!(m.len(), 48);
    }
}
