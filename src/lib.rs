//! Chess analysis engine: Stockfish 19 is the single chess authority
//! (search, move generation, legality, attacks, and game status), reached
//! through the C shim in `shim/`. This crate wraps that shim with safe Rust
//! types, move classification, and plain-language explanations, and exposes
//! the result to native apps (the Chess Analyzer iOS app) through UniFFI.
//!
//! GPL-3.0-only.

uniffi::setup_scaffolding!("chess_analyzer_engine");

pub mod analysis;
mod board_ffi;
pub mod board;
mod engine;
pub mod ffi;
pub mod san;
mod shim_api;

pub use board::{values, Board, BoardError, Move, Piece, PieceType, Side, Square, Status};
pub use san::{legal_moves_with_san, san_of};