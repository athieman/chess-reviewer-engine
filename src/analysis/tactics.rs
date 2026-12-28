//! Concrete tactical facts about a single move, for the explainer.
//!
//! Every phrase returned here is a geometric fact about the position: a
//! capture that wins material (judged by Stockfish's static exchange
//! evaluation), a fork, a pin, a skewer, a rescue of a hanging piece, a
//! knight outpost, or a rook on an open file. Nothing speculative — if the
//! geometry is not on the board, no phrase is returned.

use crate::board::values;
use crate::board::{Board, Move, Piece, PieceType, Side, Square};
use crate::san::legal_moves_with_san;
use std::collections::HashSet;

/// The net-gain threshold for claiming a capture, in Stockfish's Value
/// units: the exchange evaluation must show the mover netting at least the
/// named piece's value. An undefended capture nets exactly the piece value;
/// anything defended (and recaptured) nets less, so the claim stays honest.
fn win_threshold(pc: Piece) -> i32 {
    match pc.kind {
        PieceType::Pawn => values::PAWN,
        PieceType::Knight => values::KNIGHT,
        PieceType::Bishop => values::BISHOP,
        PieceType::Rook => values::ROOK,
        PieceType::Queen => values::QUEEN,
        PieceType::King => 0,
    }
}

/// Describe the concrete tactical point of `mv` (played by the side to move)
/// in `board`, if there is one worth naming: a winning capture, a fork, a
/// pin, or a skewer. Returns phrases like "wins a pawn", "forks the king and
/// the queen", "pins the knight to the queen".
pub fn tactic_phrase(board: &Board, mv: &Move) -> Option<String> {
    // Promotions get the explainer's own promotion phrasing; skip the
    // capture claim but still check the geometry of the new piece.
    if mv.promotion.is_none() {
        if let Some(phrase) = capture_phrase(board, mv) {
            return Some(phrase);
        }
    }
    let mover = board.side();
    let mut after = board.clone();
    if after.make(*mv).is_err() {
        return None; // caller handed us an illegal move; nothing to describe
    }
    let to = mv.to;
    let moved = after.piece_at(to)?;

    if let Some(phrase) = fork_phrase(&after, to, moved, mover) {
        return Some(phrase);
    }
    if let Some(phrase) = pin_or_skewer_phrase(board, &after, to, moved, mover) {
        return Some(phrase);
    }
    // Quiet improvements — but never for captures: a losing capture is not
    // an "open file" celebration.
    if board.piece_at(mv.to).is_none() && !board.is_en_passant(*mv) {
        if let Some(phrase) = quiet_upgrade_phrase(board, &after, to, moved, mover) {
            return Some(phrase);
        }
    }
    None
}

/// The tactical problem with the played (bad) move, in chess terms: a
/// capture the opponent now wins material with, or a piece the move leaves
/// hanging. Phrases like "allows Qxd4, winning a knight" or "leaves the
/// queen hanging" slot in after the played move's name.
pub fn played_move_problem(board: &Board, played: &Move) -> Option<String> {
    let mut after = board.clone();
    if after.make(*played).is_err() {
        return None;
    }
    let mover = board.side();

    // A concrete refutation beats a vague "hanging": the opponent has a
    // capture that wins material by the exchange evaluation. (Legality makes
    // every capture an opponent capture; no side filter is needed.)
    if let Some(phrase) = winning_capture_phrase(&after) {
        return Some(format!("allows {phrase}"));
    }
    // Otherwise name the most valuable piece left attacked and undefended.
    hanging_piece(&after, mover).map(|name| format!("leaves {name} hanging"))
}

/// The strongest material-winning capture in `board`, phrased like
/// "Qxd4, winning a knight".
fn winning_capture_phrase(board: &Board) -> Option<String> {
    let mut best: Option<(i32, String)> = None;
    for (mv, san) in legal_moves_with_san(board) {
        let captured = match board.piece_at(mv.to) {
            Some(pc) => pc,
            None if board.is_en_passant(mv) => Piece {
                color: board.side().opposite(),
                kind: PieceType::Pawn,
            },
            None => continue,
        };
        let (threshold, name) = match captured.kind {
            PieceType::Pawn => (win_threshold(captured), "a pawn"),
            PieceType::Knight => (win_threshold(captured), "a knight"),
            PieceType::Bishop => (win_threshold(captured), "a bishop"),
            PieceType::Rook => (win_threshold(captured), "a rook"),
            PieceType::Queen => (win_threshold(captured), "the queen"),
            PieceType::King => continue,
        };
        if !board.see_ge(mv, threshold) {
            continue;
        }
        if best.as_ref().map_or(true, |(tier, _)| threshold > *tier) {
            // SAN stays notationally correct ("axb5"); display and speech
            // handle presentation.
            best = Some((threshold, format!("{san}, winning {name}")));
        }
    }
    best.map(|(_, phrase)| phrase)
}

/// The most valuable piece of `side` that is attacked (by the opponent) and
/// undefended.
fn hanging_piece(board: &Board, side: Side) -> Option<&'static str> {
    let mut best: Option<(i32, &'static str)> = None;
    for sq in board.squares_of(side) {
        let Some(pc) = board.piece_at(sq) else { continue };
        if pc.kind == PieceType::King {
            continue;
        }
        let attacked = board.is_attacked(sq, side.opposite());
        let defended = board.is_attacked(sq, side);
        if attacked && !defended {
            let ranked = piece_rank(pc);
            if best.map_or(true, |(v, _)| ranked.0 > v) {
                best = Some(ranked);
            }
        }
    }
    best.map(|(_, name)| name)
}

/// Concrete upgrades for quiet (non-capture) moves: rescuing a piece that
/// was attacked and undefended, a pawn-supported knight outpost, or a rook
/// or queen taking an open/semi-open file.
fn quiet_upgrade_phrase(
    before: &Board,
    after: &Board,
    to: Square,
    moved: Piece,
    mover: Side,
) -> Option<String> {
    if let Some(name) = newly_defended(before, after, mover) {
        return Some(format!("defends {name}"));
    }
    if moved.kind == PieceType::Knight && is_outpost(after, to, mover) {
        return Some(format!(
            "places the knight on an outpost on {}",
            to.name()
        ));
    }
    if matches!(moved.kind, PieceType::Rook | PieceType::Queen) {
        let file = to.file();
        let mut own_pawn = false;
        let mut enemy_pawn = false;
        for rank in 0..8u8 {
            let sq = Square::from_parts(file, rank)?;
            let pc = after.piece_at(sq);
            let is_pawn = |color: Side| pc == Some(Piece { color, kind: PieceType::Pawn });
            if is_pawn(Side::White) || is_pawn(Side::Black) {
                if (is_pawn(Side::White) && mover == Side::White)
                    || (is_pawn(Side::Black) && mover == Side::Black)
                {
                    own_pawn = true;
                } else {
                    enemy_pawn = true;
                }
            }
        }
        // Open: no pawns of either colour; semi-open: no enemy pawns (our
        // own may or may not be there); enemy pawns on the file: nothing.
        let letter = b"abcdefgh"[file as usize] as char;
        if !enemy_pawn {
            return Some(if own_pawn {
                format!("claims the semi-open {letter}-file")
            } else {
                format!("seizes the open {letter}-file")
            });
        }
    }
    None
}

/// A piece of `side` that was attacked and undefended before the move and
/// is defended after it — the move rescued it.
fn newly_defended(before: &Board, after: &Board, side: Side) -> Option<&'static str> {
    let mut best: Option<(i32, &'static str)> = None;
    for sq in before.squares_of(side) {
        let Some(pc) = before.piece_at(sq) else { continue };
        if pc.kind == PieceType::King || after.piece_at(sq) != Some(pc) {
            continue;
        }
        let was_hanging = before.is_attacked(sq, side.opposite())
            && !before.is_attacked(sq, side);
        if !was_hanging {
            continue;
        }
        if after.is_attacked(sq, side) {
            let ranked = piece_rank(pc);
            if best.map_or(true, |(v, _)| ranked.0 > v) {
                best = Some(ranked);
            }
        }
    }
    best.map(|(_, name)| name)
}

/// A classic outpost: a central square in the opponent's half, protected by
/// one of our pawns (so enemy pawns can never chase the piece away).
fn is_outpost(after: &Board, sq: Square, mover: Side) -> bool {
    let file = sq.file();
    let rank = sq.rank();
    let central = (2..=5).contains(&file);
    let deep = if mover == Side::White {
        (3..=5).contains(&rank)
    } else {
        (2..=4).contains(&rank)
    };
    central
        && deep
        && (after.pawn_attacks(mover) & (1u64 << sq.index())) != 0
}

/// A capture that survives the exchange evaluation with a name we can give.
/// Thresholds are the captured piece's Stockfish Value, so the claim
/// ("wins a knight") is only made when the exchange evaluation agrees the
/// capture nets at least the named piece.
fn capture_phrase(board: &Board, mv: &Move) -> Option<String> {
    // Only enemy pieces can be captured; guard against callers handing us
    // nonsense (the king "capturing" its own rook, for instance).
    let Some(captured) = board.piece_at(mv.to) else {
        return None;
    };
    if board.side_at(mv.to) == Some(board.side()) {
        return None;
    }
    let mover = board.piece_at(mv.from)?;

    let (threshold, phrase) = match captured.kind {
        PieceType::Pawn => (win_threshold(captured), "wins a pawn"),
        PieceType::Knight => (win_threshold(captured), "wins a knight"),
        PieceType::Bishop => (win_threshold(captured), "wins a bishop"),
        PieceType::Rook => {
            // A knight or bishop taking a rook is "the exchange".
            if matches!(mover.kind, PieceType::Knight | PieceType::Bishop) {
                (win_threshold(captured), "wins the exchange")
            } else {
                (win_threshold(captured), "wins a rook")
            }
        }
        PieceType::Queen => (win_threshold(captured), "wins the queen"),
        PieceType::King => return None,
    };

    if board.see_ge(*mv, threshold) {
        Some(phrase.to_string())
    } else {
        None
    }
}

/// The moved piece attacks two or more worthwhile enemy pieces (or gives
/// check while attacking one).
fn fork_phrase(after: &Board, to: Square, moved: Piece, mover: Side) -> Option<String> {
    let enemy = mover.opposite();
    let attack_bb = after.attacks_from(to, moved);

    // Worthwhile fork targets, most valuable first. The enemy king is
    // handled separately (as "check"), so the piece loop skips it.
    let mut targets: Vec<(i32, &'static str)> = Vec::new();
    for i in 0..64u8 {
        if attack_bb & (1u64 << i) == 0 {
            continue;
        }
        let sq = Square::from_parts(i & 7, i >> 3).expect("bit index is a square");
        if after.side_at(sq) != Some(enemy) {
            continue;
        }
        if let Some(pc) = after.piece_at(sq) {
            // Forking pawns is noise; everything else is worth naming.
            let entry = match pc.kind {
                PieceType::Queen => Some((900, "the queen")),
                PieceType::Rook => Some((500, "a rook")),
                PieceType::Bishop => Some((330, "a bishop")),
                PieceType::Knight => Some((320, "a knight")),
                PieceType::Pawn | PieceType::King => None,
            };
            if let Some(entry) = entry {
                targets.push(entry);
            }
        }
    }

    // Check counts as a fork target when the moved piece attacks the king.
    let gives_check = match after.king_square(enemy) {
        Some(ks) => attack_bb & (1u64 << ks.index()) != 0,
        None => false,
    };
    if gives_check {
        targets.push((10_000, "the king"));
    }
    if targets.len() < 2 {
        return None;
    }

    // A fork needs victims worth the trouble: the king, the queen, or two
    // pieces worth at least a rook between them.
    targets.sort_by(|a, b| b.0.cmp(&a.0));
    let worthwhile = targets[0].0 >= 900 || targets.iter().take(2).map(|t| t.0).sum::<i32>() >= 500;
    if !worthwhile {
        return None;
    }
    Some(format!("forks {} and {}", targets[0].1, targets[1].1))
}

/// Pins (absolute, then relative) and skewers created by the move.
fn pin_or_skewer_phrase(
    before: &Board,
    after: &Board,
    to: Square,
    moved: Piece,
    mover: Side,
) -> Option<String> {
    let enemy = mover.opposite();

    // Absolute pins: pieces of the enemy color that cannot move without
    // exposing their king. Report the most valuable one the move newly
    // pinned.
    let before_pins: HashSet<Square> = absolutely_pinned(before, enemy, mover).into_iter().collect();
    let newly_pinned: Vec<Square> = absolutely_pinned(after, enemy, mover)
        .into_iter()
        .filter(|sq| !before_pins.contains(sq))
        .collect();
    if !newly_pinned.is_empty() {
        let mut best: Option<(i32, &'static str)> = None;
        for sq in newly_pinned {
            if let Some(pc) = after.piece_at(sq) {
                let ranked = piece_rank(pc);
                if best.map_or(true, |(v, _)| ranked.0 > v) {
                    best = Some(ranked);
                }
            }
        }
        if let Some((_, name)) = best {
            return Some(format!("pins {name} to the king"));
        }
    }

    // Relative pins and skewers: walk the moved slider's rays for the first
    // enemy piece beyond `to`. A more valuable piece behind it means a pin;
    // a less valuable one behind a queen means a skewer. Each piece type
    // walks ONLY its own rays — a bishop "skewering" along a file or rank
    // it does not attack is a hallucination (it happened: Bxa1 with the
    // enemy queen on a file through a1 was reported as a skewer).
    let diagonals = &[(1, 1), (1, -1), (-1, 1), (-1, -1)][..];
    let orthogonals = &[(1, 0), (-1, 0), (0, 1), (0, -1)][..];
    let directions: &[(i32, i32)] = match moved.kind {
        PieceType::Bishop => diagonals,
        PieceType::Rook => orthogonals,
        PieceType::Queen => &[(1, 1), (1, -1), (-1, 1), (-1, -1), (1, 0), (-1, 0), (0, 1), (0, -1)],
        _ => &[],
    };

    for &dir in directions {
        let Some(target_sq) = first_piece_after(after, to, dir) else {
            continue;
        };
        if after.side_at(target_sq) != Some(enemy) {
            continue;
        }
        let Some(target) = after.piece_at(target_sq) else {
            continue;
        };
        if matches!(target.kind, PieceType::King | PieceType::Pawn) {
            continue;
        }
        let Some(anchor_sq) = first_piece_after(after, target_sq, dir) else {
            continue;
        };
        if after.side_at(anchor_sq) != Some(enemy) {
            continue;
        }
        let Some(anchor) = after.piece_at(anchor_sq) else {
            continue;
        };

        let (t_val, t_name) = piece_rank(target);
        let (a_val, a_name) = piece_rank(anchor);
        if a_val > t_val {
            return Some(format!("pins {t_name} to {a_name}"));
        }
        if t_val > a_val && target.kind == PieceType::Queen {
            return Some(format!("skewers {t_name}"));
        }
    }
    None
}

/// Squares of `side`'s pieces that are absolutely pinned by `by`'s sliders:
/// an enemy slider attacks the piece and `side`'s king sits behind it on the
/// same ray. (Stockfish exposes pinners and check info, but not a pinned-
/// pieces bitboard, so this derives pins from the ray geometry.)
pub(crate) fn absolutely_pinned(board: &Board, side: Side, by: Side) -> Vec<Square> {
    let king = match board.king_square(side) {
        Some(k) => k,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for sq in board.squares_of(side) {
        let pc = match board.piece_at(sq) {
            Some(pc) => pc,
            None => continue,
        };
        if pc.kind == PieceType::King {
            continue;
        }
        for t in board.attackers_to(sq, by) {
            let tpc = match board.piece_at(t) {
                Some(tpc) => tpc,
                None => continue,
            };
            if tpc.color != by
                || !matches!(tpc.kind, PieceType::Bishop | PieceType::Rook | PieceType::Queen)
            {
                continue;
            }
            // Unit step from sq toward the attacker; if the king is the
            // first piece in the opposite direction, the piece is pinned.
            let df = (t.file() as i32 - sq.file() as i32).signum();
            let dr = (t.rank() as i32 - sq.rank() as i32).signum();
            if first_piece_after_dir(board, sq, -df, -dr) == Some(king) {
                out.push(sq);
                break;
            }
        }
    }
    out
}

/// The first piece after `from` stepping in direction `dir`, or None when
/// the ray leaves the board first.
fn first_piece_after(board: &Board, from: Square, dir: (i32, i32)) -> Option<Square> {
    first_piece_after_dir(board, from, dir.0, dir.1)
}

fn first_piece_after_dir(board: &Board, from: Square, df: i32, dr: i32) -> Option<Square> {
    let mut file = from.file() as i32;
    let mut rank = from.rank() as i32;
    loop {
        file += df;
        rank += dr;
        if !(0..8).contains(&file) || !(0..8).contains(&rank) {
            return None;
        }
        let sq = Square::from_parts(file as u8, rank as u8).expect("bounds checked above");
        if board.piece_at(sq).is_some() {
            return Some(sq);
        }
    }
}

/// (value, "the piece") for phrasing; values only order candidates.
fn piece_rank(pc: Piece) -> (i32, &'static str) {
    match pc.kind {
        PieceType::Queen => (900, "the queen"),
        PieceType::Rook => (500, "the rook"),
        PieceType::Bishop => (330, "the bishop"),
        PieceType::Knight => (320, "the knight"),
        PieceType::Pawn => (100, "the pawn"),
        PieceType::King => (0, "the king"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phrase(fen: &str, uci: &str) -> Option<String> {
        let board = Board::from_fen(fen).expect("fen");
        let mv = Move::from_uci(uci).expect("uci");
        tactic_phrase(&board, &mv)
    }

    fn problem(fen: &str, uci: &str) -> Option<String> {
        let board = Board::from_fen(fen).expect("fen");
        let mv = Move::from_uci(uci).expect("uci");
        played_move_problem(&board, &mv)
    }

    #[test]
    fn wins_an_undefended_rook() {
        // White rook h1 takes the undefended black rook on h7.
        let p = phrase("4k3/7r/8/8/8/8/8/4K2R w - - 0 1", "h1h7");
        // Rook takes rook: "a rook" — "the exchange" is reserved for a minor
        // piece taking a rook.
        assert_eq!(p.as_deref(), Some("wins a rook"));
    }

    #[test]
    fn does_not_claim_a_losing_capture() {
        // White queen "takes" the rook on h6, but the black queen on h8
        // recaptures: the exchange loses material, so nothing may be claimed.
        let p = phrase("6kq/8/7r/8/8/8/3QK3/8 w - - 0 1", "d2h6");
        assert_eq!(p, None);
    }

    #[test]
    fn knight_fork_on_king_and_queen() {
        // Ne5-d7+ forks the king on g8 and the queen on b6.
        let p = phrase("5k2/8/1q6/4N3/8/8/8/4K3 w - - 0 1", "e5d7");
        assert_eq!(p.as_deref(), Some("forks the king and the queen"));
    }

    #[test]
    fn ignores_a_fork_of_two_pawns() {
        // Nd6 hits the pawns on f7 and f5 — a fork of two pawns is not worth
        // naming.
        let p = phrase("4k3/5p2/8/5p2/4N3/8/8/4K3 w - - 0 1", "e4d6");
        assert_eq!(p, None);
    }

    #[test]
    fn absolute_pin_to_the_king() {
        // Re1 pins the knight on e5 to the king on e8. (The original
        // fixture had the king on d1, making Ra1-e1 illegal — it passed
        // through its own king, which an unvalidating board tolerated.
        // The shim validates.)
        let p = phrase("4k3/8/8/4n3/8/8/8/R4K2 w - - 0 1", "a1e1");
        assert_eq!(p.as_deref(), Some("pins the knight to the king"));
    }

    #[test]
    fn relative_pin_behind_a_queen() {
        // White rook to e1; the black knight on e5 is lined up with the
        // black queen on e8 (the king sits off the line on g8).
        let p = phrase("6k1/4q3/8/4n3/8/8/8/R4K2 w - - 0 1", "a1e1");
        assert_eq!(p.as_deref(), Some("pins the knight to the queen"));
    }

    #[test]
    fn skewer_of_the_queen() {
        // White rook to e1 attacks the black queen on e4 with the black
        // rook on e8 behind it: a skewer.
        let p = phrase("4r1k1/8/8/4q3/8/8/8/R4K2 w - - 0 1", "a1e1");
        assert_eq!(p.as_deref(), Some("skewers the queen"));
    }

    #[test]
    fn bishop_does_not_claim_a_skewer_along_a_non_diagonal_ray() {
        // Regression: Bxa1 takes the rook on a1 (the queen on d1 recaptures,
        // so no "wins the exchange" claim). The queen sits on RANK 1 through
        // a1, not on the bishop's diagonal, so there is no skewer -- yet the
        // ray walk used to scan the bishop's file/rank rays too and claimed
        // "skewers the queen" with the rook on g1 as the anchor.
        let p = phrase("4k3/8/5B2/8/8/8/7K/r2q2r1 w - - 0 1", "f6a1");
        assert_eq!(p, None);
    }

    #[test]
    fn bishop_does_not_claim_a_pin_along_a_non_diagonal_ray() {
        // Same geometry, pin flavour: the bishop on d4 recaptures on a1, so
        // no "wins the exchange" claim; along RANK 1 the knight on c1 sits
        // in front of the queen on f1, and the old ray walk claimed "pins
        // the knight to the queen" through a bishop that does not attack
        // along ranks at all.
        let p = phrase("4k3/8/8/8/3b4/2B5/7K/r1n2q2 w - - 0 1", "c3a1");
        assert_eq!(p, None);
    }

    #[test]
    fn no_phrase_for_a_quiet_king_move() {
        // ("4KR2" puts the rook on f1, so the king steps to d1.)
        let p = phrase("4k3/8/8/8/8/8/8/4KR2 w - - 0 1", "e1d1");
        assert_eq!(p, None);
    }

    #[test]
    fn names_the_refutation_the_played_move_allows() {
        // White plays Ne4 (a knight jump into a hole on the queen's
        // diagonal); the queen on d5 takes it for free — nothing defends
        // e4. (The original test used "c3d4", which is not a knight move at
        // all; the previous engine's unvalidating make teleported the piece
        // and the test passed on an illegitimate position. The shim
        // validates.)
        let p = problem(
            "rnb1kbnr/pppppppp/8/3q4/8/2N5/PPPPPPPP/R1BQKBNR w KQkq - 0 1",
            "c3e4",
        );
        assert_eq!(p.as_deref(), Some("allows Qxe4, winning a knight"));
    }

    #[test]
    fn quiet_solid_moves_have_no_named_problem() {
        let p = problem(
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "b1c3",
        );
        assert_eq!(p, None);
    }

    #[test]
    fn outpost_knight_is_named() {
        // Ne3-d5: central, in White's half of enemy territory, supported by
        // the e4 pawn.
        let p = phrase("4k3/8/8/8/4P3/4N3/8/4K3 w - - 0 1", "e3d5");
        assert_eq!(
            p.as_deref(),
            Some("places the knight on an outpost on d5")
        );
    }

    #[test]
    fn rook_on_an_open_file_is_named() {
        let p = phrase("4k3/8/8/8/8/8/8/R3K3 w - - 0 1", "a1d1");
        assert_eq!(p.as_deref(), Some("seizes the open d-file"));
    }

    #[test]
    fn rook_on_a_semi_open_file_is_named() {
        // The d-file carries a White pawn but no Black pawn.
        let p = phrase("4k3/8/8/8/8/8/3P4/R3K3 w - - 0 1", "a1d1");
        assert_eq!(p.as_deref(), Some("claims the semi-open d-file"));
    }

    #[test]
    fn rescuing_a_hanging_piece_is_named() {
        // The knight on d4 is attacked by the f5 knight and undefended;
        // Qh2-d2 defends it down the open d-file.
        let p = phrase("4k3/8/8/5n2/3N4/8/7Q/4K3 w - - 0 1", "h2d2");
        assert_eq!(p.as_deref(), Some("defends the knight"));
    }
}