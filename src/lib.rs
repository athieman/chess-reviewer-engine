//! Chess analysis engine: Stockfish 19 is the single chess authority
//! (search, move generation, legality, attacks), reached through the C
//! shim in `shim/`. This crate wraps that shim with safe Rust types.
//!
//! GPL-3.0-only.

pub mod board;
mod ffi;
pub mod san;

pub use board::{Board, BoardError, Move, Piece, PieceType, Side, Square, Status};