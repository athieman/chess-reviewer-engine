//! Safe Rust wrapper around the Stockfish shim's board API, with the
//! engine's own board types (`Square`, `Piece`, `Side`, `Move`).
//!
//! Stockfish's internal `Position` (reached through the C shim) is the
//! single chess authority: move generation, legality, attacks, and game
//! status all come from Stockfish. This module adds types, memory safety,
//! and FEN/UCI parsing — no independent chess logic.
//!
//! # Threading
//!
//! `Board` is `Send` but not `Sync`: one board per thread. Boards are
//! independent (each owns a Stockfish `Position`).

use std::ffi::CStr;
use std::fmt;
use std::os::raw::{c_char, c_int};
use std::ptr;

use crate::board_ffi as ffi;

// ---------------------------------------------------------------------------
// Squares
// ---------------------------------------------------------------------------

/// A square on the board: 0 = a1, 1 = b1, ..., 63 = h8.
/// (file + rank_index * 8, the Stockfish encoding.)
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Square(u8);

impl Square {
    /// From 0-based file ('a' = 0) and rank ('1' = 0).
    pub const fn from_parts(file: u8, rank: u8) -> Option<Square> {
        if file < 8 && rank < 8 {
            Some(Square(rank * 8 + file))
        } else {
            None
        }
    }

    /// Parse algebraic square notation: "e4", "a1", "h8".
    pub fn from_name(s: &str) -> Option<Square> {
        let b = s.as_bytes();
        if b.len() != 2 {
            return None;
        }
        let file = b[0].wrapping_sub(b'a');
        let rank = b[1].wrapping_sub(b'1');
        Self::from_parts(file, rank)
    }

    /// 0-based file index ('a' = 0).
    pub const fn file(self) -> u8 {
        self.0 & 7
    }

    /// 0-based rank index ('1' = 0).
    pub const fn rank(self) -> u8 {
        self.0 >> 3
    }

    /// Raw index (0..63).
    pub const fn index(self) -> u8 {
        self.0
    }

    /// Algebraic name: "e4".
    pub fn name(self) -> String {
        let mut s = [b'a'; 2];
        s[0] = b'a' + self.file();
        s[1] = b'1' + self.rank();
        String::from_utf8(s.to_vec()).expect("ascii")
    }
}

impl fmt::Display for Square {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

// ---------------------------------------------------------------------------
// Sides, piece types, pieces
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Side {
    White,
    Black,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::White => Side::Black,
            Side::Black => Side::White,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum PieceType {
    Pawn = 1,
    Knight = 2,
    Bishop = 3,
    Rook = 4,
    Queen = 5,
    King = 6,
}

impl PieceType {
    const fn from_index(i: u8) -> Option<PieceType> {
        // 1..6 = P N B R Q K
        match i {
            1 => Some(PieceType::Pawn),
            2 => Some(PieceType::Knight),
            3 => Some(PieceType::Bishop),
            4 => Some(PieceType::Rook),
            5 => Some(PieceType::Queen),
            6 => Some(PieceType::King),
            _ => None,
        }
    }

    /// 1..6 (P N B R Q K), matching the shim's piece encoding.
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// SAN piece letter ("N", "B", "R", "Q", "K"; empty for pawn).
    pub const fn san_letter(self) -> &'static str {
        match self {
            PieceType::Pawn => "",
            PieceType::Knight => "N",
            PieceType::Bishop => "B",
            PieceType::Rook => "R",
            PieceType::Queen => "Q",
            PieceType::King => "K",
        }
    }

    /// UCI promotion letter (never "p").
    const fn uci_letter(self) -> &'static str {
        match self {
            PieceType::Knight => "n",
            PieceType::Bishop => "b",
            PieceType::Rook => "r",
            PieceType::Queen => "q",
            _ => "",
        }
    }
}

/// A piece: color plus type.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Piece {
    pub color: Side,
    pub kind: PieceType,
}

impl Piece {
    /// Decode the shim's piece code (0 = empty, 1..6 white, 9..14 black).
    fn from_code(code: c_int) -> Option<Piece> {
        match code {
            1..=6 => {
                let kind = PieceType::from_index(code as u8)?;
                Some(Piece { color: Side::White, kind })
            }
            9..=14 => {
                let kind = PieceType::from_index((code - 8) as u8)?;
                Some(Piece { color: Side::Black, kind })
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Moves
// ---------------------------------------------------------------------------

/// A move: from, to, and optional promotion piece.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Move {
    pub from: Square,
    pub to: Square,
    pub promotion: Option<PieceType>,
}

impl Move {
    /// Parse a UCI move: "e2e4" or "e7e8q".
    pub fn from_uci(s: &str) -> Option<Move> {
        let b = s.as_bytes();
        let (from, to, promotion) = match b.len() {
            4 => (Square::from_name(&s[0..2])?, Square::from_name(&s[2..4])?, None),
            5 => {
                let promo = match b[4] {
                    b'q' => PieceType::Queen,
                    b'r' => PieceType::Rook,
                    b'b' => PieceType::Bishop,
                    b'n' => PieceType::Knight,
                    _ => return None,
                };
                (
                    Square::from_name(&s[0..2])?,
                    Square::from_name(&s[2..4])?,
                    Some(promo),
                )
            }
            _ => return None,
        };
        Some(Move { from, to, promotion })
    }

    /// UCI string: "e2e4", "e7e8q".
    pub fn to_uci(&self) -> String {
        let mut s = String::with_capacity(5);
        s.push_str(&self.from.name());
        s.push_str(&self.to.name());
        if let Some(p) = self.promotion {
            s.push_str(p.uci_letter());
        }
        s
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_uci())
    }
}

// ---------------------------------------------------------------------------
// Errors and status
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoardError {
    /// The FEN could not be parsed or is not a legitimate position.
    InvalidFen,
    /// The move is not legal in the current position.
    IllegalMove,
}

impl fmt::Display for BoardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BoardError::InvalidFen => f.write_str("invalid FEN"),
            BoardError::IllegalMove => f.write_str("illegal move"),
        }
    }
}

impl std::error::Error for BoardError {}

/// Game-status bits for the current position.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Status {
    pub in_check: bool,
    pub checkmate: bool,
    pub stalemate: bool,
}

impl Status {
    pub fn is_game_over(self) -> bool {
        self.checkmate || self.stalemate
    }
}

// ---------------------------------------------------------------------------
// Board
// ---------------------------------------------------------------------------

/// Stockfish's Value scale (Stockfish `types.h`), used for SEE thresholds.
pub mod values {
    pub const PAWN: i32 = 208;
    pub const KNIGHT: i32 = 781;
    pub const BISHOP: i32 = 825;
    pub const ROOK: i32 = 1276;
    pub const QUEEN: i32 = 2538;
}

const MAX_LEGAL_MOVES: usize = 256;

/// A chess position backed by Stockfish.
pub struct Board {
    handle: *mut std::os::raw::c_void,
}

// The shim handle is only touched through &mut self or shared-read methods
// that the C API treats as const; boards are never aliased mutably.
unsafe impl Send for Board {}

impl Board {
    /// The standard start position. Panics if the shim cannot allocate.
    pub fn new() -> Board {
        let handle = unsafe { ffi::sf_board_create() };
        if handle.is_null() {
            panic!("sf_board_create failed");
        }
        Board { handle }
    }

    /// A board from a FEN. On error the board is left at the start position
    /// (the shim guarantees this), but prefer [`Board::from_fen`].
    pub fn from_fen(fen: &str) -> Result<Board, BoardError> {
        let mut b = Board::new();
        b.set_fen(fen)?;
        Ok(b)
    }

    /// Replace the position with one from a FEN. On error the board is
    /// reset to the standard start position.
    pub fn set_fen(&mut self, fen: &str) -> Result<(), BoardError> {
        let rc = with_cstr(fen, |p| unsafe { ffi::sf_board_set_fen(self.handle, p) });
        if rc == 0 {
            Ok(())
        } else {
            Err(BoardError::InvalidFen)
        }
    }

    /// The canonical FEN of the current position.
    pub fn fen(&self) -> String {
        let mut buf = vec![0 as c_char; 128];
        let n = unsafe { ffi::sf_board_fen(self.handle, buf.as_mut_ptr(), 128) };
        if n <= 0 {
            return String::new();
        }
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, n as usize) })
            .into_owned()
    }

    /// Side to move.
    pub fn side(&self) -> Side {
        match unsafe { ffi::sf_board_side(self.handle) } {
            1 => Side::Black,
            _ => Side::White,
        }
    }

    /// Piece on a square, if occupied.
    pub fn piece_at(&self, sq: Square) -> Option<Piece> {
        Piece::from_code(unsafe { ffi::sf_board_piece(self.handle, sq.index() as c_int) })
    }

    /// Occupancy as a 64-bit bitboard (bit `sq.index()` set per piece).
    /// Provided for callers that want bitmap reasoning; the shim remains
    /// the authority for all chess logic.
    pub fn occupancy(&self) -> u64 {
        let mut bits = 0u64;
        for i in 0..64u8 {
            if self.piece_at(Square(i)).is_some() {
                bits |= 1u64 << i;
            }
        }
        bits
    }

    /// En-passant target square, if one exists. Note: Stockfish reports the
    /// ep square only when an ep capture is actually legal, so this is
    /// exactly the set of squares an ep capture could land on.
    pub fn ep_square(&self) -> Option<Square> {
        match unsafe { ffi::sf_board_ep_square(self.handle) } {
            s if s >= 0 => Square::from_parts(s as u8 & 7, s as u8 >> 3),
            _ => None,
        }
    }

    /// All legal moves, in Stockfish's generation order.
    pub fn legal_moves(&self) -> Vec<Move> {
        let mut buf: Vec<[c_char; 8]> = vec![[0; 8]; MAX_LEGAL_MOVES];
        let n = unsafe {
            ffi::sf_board_legal_moves(self.handle, buf.as_mut_ptr(), MAX_LEGAL_MOVES as c_int)
        };
        if n <= 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n as usize {
            let s = unsafe { CStr::from_ptr(buf[i].as_ptr() as *const c_char) };
            if let Some(m) = Move::from_uci(&s.to_string_lossy()) {
                out.push(m);
            }
        }
        out
    }

    /// Is this move legal right now?
    pub fn is_legal(&self, m: Move) -> bool {
        with_cstr(&m.to_uci(), |p| unsafe { ffi::sf_board_is_legal(self.handle, p) }) == 1
    }

    /// Make a move. Returns [`BoardError::IllegalMove`] without modifying
    /// the board if the move is not legal.
    pub fn make(&mut self, m: Move) -> Result<(), BoardError> {
        let rc = with_cstr(&m.to_uci(), |p| unsafe { ffi::sf_board_make(self.handle, p) });
        match rc {
            0 => Ok(()),
            _ => Err(BoardError::IllegalMove),
        }
    }

    /// Undo the most recent [`Board::make`]. No-op if there is nothing
    /// to undo (the shim reports the error; callers should track their
    /// own move stack).
    pub fn undo(&mut self) -> Result<(), BoardError> {
        match unsafe { ffi::sf_board_undo(self.handle) } {
            0 => Ok(()),
            _ => Err(BoardError::IllegalMove),
        }
    }

    /// Squares attacking `sq`, by the given side.
    pub fn attackers_to(&self, sq: Square, by: Side) -> Vec<Square> {
        let mut buf = [0 as c_int; 32];
        let n = unsafe {
            ffi::sf_board_attackers(
                self.handle,
                sq.index() as c_int,
                by as c_int,
                buf.as_mut_ptr(),
                32,
            )
        };
        if n <= 0 {
            return Vec::new();
        }
        buf[..n as usize]
            .iter()
            .filter_map(|&s| Square::from_parts((s as u8) & 7, s as u8 >> 3))
            .collect()
    }

    /// Is `sq` attacked by `by`?
    pub fn is_attacked(&self, sq: Square, by: Side) -> bool {
        !self.attackers_to(sq, by).is_empty()
    }

    /// Check / checkmate / stalemate status.
    pub fn status(&self) -> Status {
        let s = unsafe { ffi::sf_board_status(self.handle) };
        Status {
            in_check: s & ffi::SF_BOARD_IN_CHECK != 0,
            checkmate: s & ffi::SF_BOARD_CHECKMATE != 0,
            stalemate: s & ffi::SF_BOARD_STALEMATE != 0,
        }
    }

    /// The side's king square.
    pub fn king_square(&self, side: Side) -> Option<Square> {
        match unsafe { ffi::sf_board_king_square(self.handle, side as c_int) } {
            s if s >= 0 => Square::from_parts((s as u8) & 7, s as u8 >> 3),
            _ => None,
        }
    }

    /// Bitmask of squares attacked by `side`'s pawns (bit `sq.index()`).
    pub fn pawn_attacks(&self, side: Side) -> u64 {
        unsafe { ffi::sf_board_pawn_attacks(self.handle, side as c_int) }
    }

    /// Bitmask of squares attacked by `piece` if it stood on `sq`, using
    /// the position's occupancy for sliders (pawns ignore occupancy).
    pub fn attacks_from(&self, sq: Square, piece: Piece) -> u64 {
        let code = match piece.color {
            Side::White => piece.kind as u8,          // 1..6
            Side::Black => 8 + piece.kind as u8,      // 9..14
        } as c_int;
        unsafe { ffi::sf_board_attacks_from(self.handle, sq.index() as c_int, code) }
    }

    /// Static exchange evaluation: does `mv` win at least `threshold`
    /// material (Stockfish Value units — see [`values`])? False for illegal
    /// moves and when the exchange evaluation disagrees.
    pub fn see_ge(&self, mv: Move, threshold: i32) -> bool {
        with_cstr(&mv.to_uci(), |p| unsafe {
            ffi::sf_board_see_ge(self.handle, p, threshold) == 1
        })
    }

    /// All squares occupied by `side`, in square order.
    pub fn squares_of(&self, side: Side) -> Vec<Square> {
        (0..64u8)
            .filter_map(|i| Square::from_parts(i & 7, i >> 3))
            .filter(|&s| self.piece_at(s).is_some_and(|p| p.color == side))
            .collect()
    }

    /// Color of the piece on `sq`, if occupied.
    pub fn side_at(&self, sq: Square) -> Option<Side> {
        self.piece_at(sq).map(|p| p.color)
    }

    /// Is `mv` an en passant capture? A sideways pawn move to an empty
    /// square (a pawn can only change files by capturing).
    pub fn is_en_passant(&self, mv: Move) -> bool {
        matches!(self.piece_at(mv.from), Some(Piece { kind: PieceType::Pawn, .. }))
            && mv.from.file() != mv.to.file()
            && self.piece_at(mv.to).is_none()
    }

    /// An independent copy of this position.
    ///
    /// Implemented as a FEN round-trip: piece placement, side to move,
    /// castling rights, ep square, and clocks carry over, but move history
    /// (repetition detection state) does not. The analysis layer clones
    /// boards for branching only, which FEN clones support fully.
    pub fn clone_position(&self) -> Board {
        Board::from_fen(&self.fen()).expect("own FEN must round-trip")
    }
}

impl Clone for Board {
    fn clone(&self) -> Board {
        self.clone_position()
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::sf_board_destroy(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

/// Run `f` with a NUL-terminated copy of `s`.
fn with_cstr<R, F: FnOnce(*const c_char) -> R>(s: &str, f: F) -> R {
    let c = std::ffi::CString::new(s.as_bytes()).expect("interior NUL in chess string");
    f(c.as_ptr())
}

#[cfg(test)]
mod tests;