//! Tests for the safe Board wrapper. Expectations mirror the shim's C test
//! suite (`shim/sf_board_test.c`), which is validated against canonical
//! perft values and Stockfish's own internal perft.

use super::*;

const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

fn sq(name: &str) -> Square {
    Square::from_name(name).expect("valid square")
}

fn mv(s: &str) -> Move {
    Move::from_uci(s).expect("valid uci")
}

fn piece(c: char, color: Side) -> Piece {
    let kind = match c {
        'p' => PieceType::Pawn,
        'n' => PieceType::Knight,
        'b' => PieceType::Bishop,
        'r' => PieceType::Rook,
        'q' => PieceType::Queen,
        'k' => PieceType::King,
        _ => panic!("bad piece"),
    };
    Piece { color, kind }
}

#[test]
fn square_round_trip() {
    assert_eq!(sq("a1"), Square::from_parts(0, 0).unwrap());
    assert_eq!(sq("e4"), Square::from_parts(4, 3).unwrap());
    assert_eq!(sq("h8"), Square::from_parts(7, 7).unwrap());
    assert_eq!(sq("e4").name(), "e4");
    assert!(Square::from_name("z9").is_none());
    assert!(Square::from_name("e").is_none());
}

#[test]
fn move_round_trip() {
    let m = mv("e2e4");
    assert_eq!(m.from, sq("e2"));
    assert_eq!(m.to, sq("e4"));
    assert_eq!(m.promotion, None);
    assert_eq!(m.to_uci(), "e2e4");

    let p = mv("e7e8q");
    assert_eq!(p.promotion, Some(PieceType::Queen));
    assert_eq!(p.to_uci(), "e7e8q");

    assert!(Move::from_uci("e2e4x").is_none());
    assert!(Move::from_uci("e2").is_none());
}

#[test]
fn start_position() {
    let b = Board::new();
    assert_eq!(b.fen(), START);
    assert_eq!(b.side(), Side::White);
    assert_eq!(b.piece_at(sq("e2")), Some(piece('p', Side::White)));
    assert_eq!(b.piece_at(sq("e1")), Some(piece('k', Side::White)));
    assert_eq!(b.piece_at(sq("e8")), Some(piece('k', Side::Black)));
    assert_eq!(b.piece_at(sq("a1")), Some(piece('r', Side::White)));
    assert_eq!(b.piece_at(sq("a8")), Some(piece('r', Side::Black)));
    assert_eq!(b.piece_at(sq("d4")), None);
    assert_eq!(b.ep_square(), None);
    assert_eq!(b.legal_moves().len(), 20);
    assert!(b.is_legal(mv("e2e4")));
    assert!(!b.is_legal(mv("e2e5")));
    assert!(!b.status().is_game_over());
    assert_eq!(b.occupancy().count_ones(), 32);
}

#[test]
fn make_undo_round_trip() {
    let mut b = Board::new();
    b.make(mv("e2e4")).unwrap();
    assert_eq!(
        b.fen(),
        "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1"
    );
    assert_eq!(b.side(), Side::Black);
    // Stockfish records the ep square only when an ep capture is legal;
    // after 1.e4 no black pawn can capture on e3.
    assert_eq!(b.ep_square(), None);
    b.undo().unwrap();
    assert_eq!(b.fen(), START);
    assert!(b.undo().is_err());
}

#[test]
fn illegal_make_leaves_board_unchanged() {
    let mut b = Board::new();
    assert_eq!(b.make(mv("e2e5")), Err(BoardError::IllegalMove));
    assert_eq!(b.fen(), START);
}

#[test]
fn opening_line_pieces() {
    let mut b = Board::new();
    for u in ["e2e4", "e7e5", "g1f3", "b8c6", "f1c4"] {
        b.make(mv(u)).unwrap();
    }
    assert_eq!(b.side(), Side::Black);
    assert_eq!(b.piece_at(sq("f3")), Some(piece('n', Side::White)));
    assert_eq!(b.piece_at(sq("c6")), Some(piece('n', Side::Black)));
    assert_eq!(b.piece_at(sq("c4")), Some(piece('b', Side::White)));
}

#[test]
fn en_passant() {
    let mut b = Board::new();
    for u in ["e2e4", "d7d5", "e4e5", "f7f5"] {
        b.make(mv(u)).unwrap();
    }
    assert_eq!(b.ep_square(), Some(sq("f6")));
    assert!(b.is_legal(mv("e5f6")));
    b.make(mv("e5f6")).unwrap();
    assert_eq!(b.piece_at(sq("f6")), Some(piece('p', Side::White)));
    assert_eq!(b.piece_at(sq("e5")), None);
    assert_eq!(b.piece_at(sq("f5")), None); // captured pawn gone
}

#[test]
fn check_mate_stalemate() {
    let mut b = Board::new();

    b.set_fen("4k3/8/8/8/8/8/4R3/4K3 b - - 0 1").unwrap();
    let s = b.status();
    assert!(s.in_check && !s.checkmate && !s.stalemate);

    b.set_fen("6k1/5ppp/8/8/8/8/8/R6K w - - 0 1").unwrap();
    assert!(!b.status().is_game_over());
    b.make(mv("a1a8")).unwrap();
    let s = b.status();
    assert!(s.in_check && s.checkmate && s.is_game_over());

    b.set_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
    let s = b.status();
    assert!(!s.in_check && s.stalemate && s.is_game_over());
}

#[test]
fn castling() {
    // Regression: Stockfish encodes castling as king->rook internally; the
    // shim must present canonical UCI (e1g1/e1c1) in both directions.
    let mut b = Board::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
    assert!(b.is_legal(mv("e1g1")));
    assert!(b.is_legal(mv("e1c1")));
    b.make(mv("e1g1")).unwrap();
    assert_eq!(b.fen(), "r3k2r/8/8/8/8/8/8/R4RK1 b kq - 1 1");
    b.undo().unwrap();
    b.make(mv("e1c1")).unwrap();
    assert_eq!(b.fen(), "r3k2r/8/8/8/8/8/8/2KR3R b kq - 1 1");
}

#[test]
fn promotion() {
    let mut b = Board::from_fen("8/6P1/8/8/8/8/6k1/4K3 w - - 0 1").unwrap();
    assert!(b.is_legal(mv("g7g8q")));
    assert!(b.is_legal(mv("g7g8n")));
    assert!(!b.is_legal(mv("g7g8"))); // promotion piece required
    b.make(mv("g7g8q")).unwrap();
    assert_eq!(b.piece_at(sq("g8")), Some(piece('q', Side::White)));
}

#[test]
fn attackers() {
    let b = Board::from_fen("4k3/8/8/4p3/8/8/8/3QK3 w - - 0 1").unwrap();
    // d4: black pawn e5 captures down; white queen d1 has the open d-file
    assert_eq!(b.attackers_to(sq("d4"), Side::Black), vec![sq("e5")]);
    assert_eq!(b.attackers_to(sq("d4"), Side::White), vec![sq("d1")]);
    assert!(b.is_attacked(sq("d4"), Side::Black));
    assert!(b.is_attacked(sq("d4"), Side::White));

    let b = Board::from_fen("4k3/8/8/8/8/8/RQ6/4K3 w - - 0 1").unwrap();
    let mut a = b.attackers_to(sq("a1"), Side::White);
    a.sort();
    assert_eq!(a, vec![sq("a2"), sq("b2")]);
}

#[test]
fn invalid_fen_resets_to_start() {
    let mut b = Board::new();
    assert_eq!(b.set_fen("not a fen"), Err(BoardError::InvalidFen));
    assert_eq!(b.fen(), START);
    // Stockfish rejects illegitimate positions (side giving check while to
    // move, wrong number of kings, malformed rank counts, ...).
    assert!(b.set_fen("8/8/8/8/8/8/8/8 w - - 0 1").is_err());
    assert_eq!(b.fen(), START);
    assert!(b.set_fen("3Qk3/8/8/4p3/8/8/8/4K3 w - - 0 1").is_err());
    assert_eq!(b.fen(), START);
}

#[test]
fn clone_is_independent() {
    let mut b = Board::new();
    b.make(mv("e2e4")).unwrap();
    let mut c = b.clone();
    c.make(mv("e7e5")).unwrap();
    assert_ne!(b.fen(), c.fen());
    assert!(b.fen().starts_with("rnbqkbnr/pppppppp/8/8/4P3"));
    assert_eq!(c.side(), Side::White);
}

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
        b.make(m).unwrap();
        total += perft(b, depth - 1);
        b.undo().unwrap();
    }
    total
}

#[test]
fn perft_startpos() {
    // Canonical values (chessprogramming.org): the shim round-trips every
    // move through UCI strings, so this validates generation, encoding,
    // parsing, legality, and do/undo together.
    let mut b = Board::new();
    assert_eq!(perft(&mut b, 1), 20);
    assert_eq!(perft(&mut b, 2), 400);
    assert_eq!(perft(&mut b, 3), 8_902);
    assert_eq!(perft(&mut b, 4), 197_281);
    if std::env::var("PERFT_DEEP").is_ok() {
        assert_eq!(perft(&mut b, 5), 4_865_609);
        assert_eq!(perft(&mut b, 6), 119_060_324);
    }
    assert_eq!(b.fen(), START);
}

#[test]
fn perft_kiwipete() {
    // A position with castling, en passant, promotions, and pins.
    let mut b =
        Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1")
            .unwrap();
    assert_eq!(perft(&mut b, 1), 48);
    assert_eq!(perft(&mut b, 2), 2_039);
    assert_eq!(perft(&mut b, 3), 97_862);
}