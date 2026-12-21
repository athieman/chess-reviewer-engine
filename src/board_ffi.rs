//! Raw bindings to the Stockfish C shim (`shim/sf_shim.h`).
//!
//! This module is `unsafe` by nature; everything user-facing goes through
//! the safe wrapper in [`crate::board`]. Squares are 0..63 with a1 = 0.
//! Pieces: 0 = empty, 1..6 = white P N B R Q K, 9..14 = black (Stockfish's
//! `Piece` encoding). Moves cross the boundary as UCI strings.
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

/// Bitwise OR of the status bits returned by [`sf_board_status`].
pub const SF_BOARD_IN_CHECK: c_int = 1;
pub const SF_BOARD_CHECKMATE: c_int = 2;
pub const SF_BOARD_STALEMATE: c_int = 4;

// Entry points resolved at runtime through the shim dispatch layer: the
// Stockfish dylib (dotprod or baseline variant) is chosen for the CPU on
// first use. Signatures mirror the C shim exactly.

pub unsafe fn sf_board_create() -> *mut c_void {
    (crate::shim_api::api().board_create)()
}

pub unsafe fn sf_board_set_fen(board: *mut c_void, fen: *const c_char) -> c_int {
    (crate::shim_api::api().board_set_fen)(board, fen)
}

pub unsafe fn sf_board_destroy(board: *mut c_void) {
    (crate::shim_api::api().board_destroy)(board)
}

pub unsafe fn sf_board_fen(board: *mut c_void, buf: *mut c_char, len: c_int) -> c_int {
    (crate::shim_api::api().board_fen)(board, buf, len)
}

pub unsafe fn sf_board_side(board: *mut c_void) -> c_int {
    (crate::shim_api::api().board_side)(board)
}

pub unsafe fn sf_board_piece(board: *mut c_void, square: c_int) -> c_int {
    (crate::shim_api::api().board_piece)(board, square)
}

pub unsafe fn sf_board_ep_square(board: *mut c_void) -> c_int {
    (crate::shim_api::api().board_ep_square)(board)
}

pub unsafe fn sf_board_legal_moves(
    board: *mut c_void,
    out: *mut [c_char; 8],
    max: c_int,
) -> c_int {
    (crate::shim_api::api().board_legal_moves)(board, out, max)
}

pub unsafe fn sf_board_is_legal(board: *mut c_void, uci: *const c_char) -> c_int {
    (crate::shim_api::api().board_is_legal)(board, uci)
}

pub unsafe fn sf_board_make(board: *mut c_void, uci: *const c_char) -> c_int {
    (crate::shim_api::api().board_make)(board, uci)
}

pub unsafe fn sf_board_undo(board: *mut c_void) -> c_int {
    (crate::shim_api::api().board_undo)(board)
}

pub unsafe fn sf_board_attackers(
    board: *mut c_void,
    square: c_int,
    by_black: c_int,
    squares: *mut c_int,
    max: c_int,
) -> c_int {
    (crate::shim_api::api().board_attackers)(board, square, by_black, squares, max)
}

pub unsafe fn sf_board_status(board: *mut c_void) -> c_int {
    (crate::shim_api::api().board_status)(board)
}

pub unsafe fn sf_board_king_square(board: *mut c_void, side: c_int) -> c_int {
    (crate::shim_api::api().board_king_square)(board, side)
}

pub unsafe fn sf_board_pawn_attacks(board: *mut c_void, side: c_int) -> u64 {
    (crate::shim_api::api().board_pawn_attacks)(board, side)
}

pub unsafe fn sf_board_attacks_from(board: *mut c_void, square: c_int, piece_code: c_int) -> u64 {
    (crate::shim_api::api().board_attacks_from)(board, square, piece_code)
}

pub unsafe fn sf_board_see_ge(board: *mut c_void, uci: *const c_char, threshold: c_int) -> c_int {
    (crate::shim_api::api().board_see_ge)(board, uci, threshold)
}