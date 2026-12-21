//! Chess analysis engine: Stockfish 19 is the single chess authority
//! (search, move generation, legality, attacks), reached through the C
//! shim in `shim/`. This crate wraps that shim with safe Rust types.
//!
//! GPL-3.0-only.

pub mod board;
mod ffi;
pub mod san;

pub mod analysis;

pub use board::{values, Board, BoardError, Move, Piece, PieceType, Side, Square, Status};
pub use san::{legal_moves_with_san, san_of};