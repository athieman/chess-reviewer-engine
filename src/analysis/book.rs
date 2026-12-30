//! Opening-book classification data.
//!
//! A compact book of mainline opening sequences (SAN lines from the standard
//! starting position, in `resources/opening_book.txt`). A move counts as a
//! book move when the position before it and the move itself both appear in
//! a line. The book is parsed once, lazily, from the embedded text; every
//! line is validated by the test suite, so a typo fails the tests rather
//! than silently shrinking the book.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::analysis::pgn::normalize_san;
use crate::board::Board;
use crate::san::legal_moves_with_san;

const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// The embedded book, as newline-separated SAN lines (comments allowed).
const BOOK_TEXT: &str = include_str!("../../resources/opening_book.txt");

/// Position-and-move membership: "position key|move uci".
static BOOK: OnceLock<HashSet<String>> = OnceLock::new();

/// Positions with at least one book continuation (theory positions).
static BOOK_POSITIONS: OnceLock<HashSet<String>> = OnceLock::new();

/// True when `move_uci` is a book move from the position described by
/// `position_fen` (clock fields ignored).
pub fn is_book_move(position_fen: &str, move_uci: &str) -> bool {
    BOOK.get_or_init(|| build(false).0).contains(&entry(position_fen, move_uci))
}

/// True when the position is a THEORY position: at least one book line
/// continues from it. A non-book move played from a theory position is the
/// game's deviation from opening book (the "left theory" moment).
pub fn is_book_position(position_fen: &str) -> bool {
    BOOK_POSITIONS
        .get_or_init(|| build(false).1)
        .contains(&position_key(position_fen))
}

fn entry(position_fen: &str, move_uci: &str) -> String {
    format!("{}|{}", position_key(position_fen), move_uci)
}

/// The clock-free, canonical position key: placement, side to move,
/// castling rights, and the en passant square.
fn position_key(fen: &str) -> String {
    fen.split_whitespace().take(4).collect::<Vec<_>>().join(" ")
}

/// Parse the book. With `strict`, an illegal SAN aborts with an error (the
/// test suite's mode); otherwise the offending line is skipped so a bad
/// resource can never crash a running app — it just stops classifying.
/// Returns (position-and-move entries, theory positions).
fn build(strict: bool) -> (HashSet<String>, HashSet<String>) {
    let mut set = HashSet::new();
    let mut positions = HashSet::new();
    for line in BOOK_TEXT.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut board = match Board::from_fen(STARTPOS) {
            Ok(board) => board,
            Err(e) => {
                assert!(!strict, "book's start position is invalid: {e}");
                continue;
            }
        };
        for san in line.split_whitespace() {
            let want = normalize_san(san);
            let found = legal_moves_with_san(&board)
                .into_iter()
                .find(|(_, got)| normalize_san(got) == want)
                .map(|(mv, _)| mv);
            let Some(mv) = found else {
                if strict {
                    panic!("book line has an illegal move {san:?} in: {line}");
                }
                break;
            };
            set.insert(entry(&board.fen(), &mv.to_uci()));
            positions.insert(position_key(&board.fen()));
            // The book only ever contains legal moves (each line was validated
            // against generated legal moves), so this make cannot fail.
            board.make(mv).expect("legal book move");
        }
    }
    (set, positions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Move;

    #[test]
    fn every_book_line_is_legal() {
        // Strict build: panics if any SAN in any line is illegal in sequence.
        // The threshold only guards against catastrophic parsing loss; lines
        // share prefix positions, so entries deduplicate below lines×moves.
        let (set, positions) = build(true);
        assert!(set.len() > 150, "book looks too small: {} entries", set.len());
        assert!(!positions.is_empty());
        // Every entry's position is a theory position by construction.
        assert!(positions.contains(&position_key(STARTPOS)));
    }

    #[test]
    fn first_moves_and_mainlines_are_book_moves() {
        // The two most common first moves.
        assert!(is_book_move(STARTPOS, "e2e4"));
        assert!(is_book_move(STARTPOS, "d2d4"));
        // An off-beat first move is not book.
        assert!(!is_book_move(STARTPOS, "b2b3"));
        // A Ruy Lopez sequence: e4 e5 Nf3 Nc6 Bb5 — the bishop move must be
        // found in the position it was played from, not just anywhere.
        let mut board = Board::from_fen(STARTPOS).unwrap();
        for uci in ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5"] {
            let mv = Move::from_uci(uci).unwrap();
            assert!(is_book_move(&board.fen(), uci), "{uci} should be a book move");
            board.make(mv).unwrap();
        }
        // After 3.Bb5 it is Black's turn; the book continues 3...a6, and a
        // white knight jump is neither in the line nor Black's to move.
        assert!(!is_book_move(&board.fen(), "g1h3"));
        assert!(!is_book_move(&board.fen(), "h7h5"));
    }

    #[test]
    fn garbage_positions_are_never_book() {
        assert!(!is_book_move("not a fen", "e2e4"));
        // A mid-game position that happens to contain e4 on e2 is not the
        // book's start position.
        assert!(!is_book_move(
            "4k3/8/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "e2e4"
        ));
    }
}