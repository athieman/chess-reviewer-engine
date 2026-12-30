/*
 * C shim over Stockfish 19, for embedding in a Rust chess analysis library.
 *
 * Two APIs share one Stockfish installation:
 *   - Search: best move (UCI), score (cp or mate), depth for a position.
 *   - Board (P1): FEN set/get, piece/side queries, legal move lists (UCI),
 *     make/undo, attack queries, check/mate/stalemate status — enough for
 *     the analysis layer to do its own move reasoning without any other
 *     chess library. Stockfish's internal C++ Position is the single chess
 *     authority.
 *
 * Threading: one engine per sf_create; sf_search blocks the calling thread
 * for the duration of the search. Stockfish runs its own worker threads.
 *
 * License: GPL-3.0, matching Stockfish.
 */
#ifndef SF_SHIM_H
#define SF_SHIM_H

#ifdef __cplusplus
extern "C" {
#endif

/// One completed search's result.
/// bestmove: UCI string ("e2e4", promotions "e7e8q"); empty if none.
/// score_cp: centipawns from the side-to-move's perspective (Stockfish's
///   internal cp scale, matching what UCI prints). Mate scores are reported
///   as +/-30000 alongside mate_in.
/// mate_in: 0 when no forced mate; otherwise the signed number of MOVES
///   (positive = side to move mates, negative = side to move is mated).
/// depth: last completed search depth.
/// nodes: total nodes searched; time_ms: wall-clock search duration.
typedef struct {
    char bestmove[8];
    int  score_cp;
    int  mate_in;
    int  depth;
    unsigned long long nodes;
    unsigned long long time_ms;
} SFSearchResult;

/// Search limits for sf_search_limits. Zero = no limit for that field.
/// `nodes` is a soft node cap (Stockfish's LimitsType::nodes).
typedef struct {
    unsigned long long movetime_ms;
    int                 depth;
    unsigned long long nodes;
} SFLimits;

/// Create an engine. `net_file` is the FULL path to the NNUE network file
/// (nn-*.nnue); pass NULL to rely on the default lookup. Stockfish derives
/// the network directory from this path's parent, so a bare directory does
/// not work — give the file itself. `hash_mb` and `threads` size the engine
/// (0 = engine defaults).
void* sf_create(const char* net_file, int hash_mb, int threads);

/// Destroy an engine (waits for any running search).
void sf_destroy(void* engine);

/// Set the position from a FEN (no moves). Returns 0 on success, nonzero on
/// error (bad FEN, etc.).
int sf_set_position(void* engine, const char* fen);

/// Blocking search: set `fen`, run with a `movetime_ms` budget, wait for
/// completion, and return the result.
SFSearchResult sf_search(void* engine, const char* fen, unsigned long long movetime_ms);

/// Blocking search with explicit limits (movetime, depth, soft nodes).
SFSearchResult sf_search_limits(void* engine, const char* fen, SFLimits limits);

/// Blocking search restricted to a list of root moves (UCI, lowercase or
/// not). The engine searches exactly these moves and nothing else, so the
/// returned best/score is the strongest move WITHIN the list — pass all
/// legal moves except one to get the second-best of the position. An empty
/// or NULL list searches every legal move (Stockfish's fallback).
SFSearchResult sf_search_moves(void* engine, const char* fen, SFLimits limits,
                               const char* const* moves, int move_count);

/// Request the running search stop (sf_search then returns early).
void sf_stop(void* engine);

/// Set the number of search threads (clamped to 1..=MaxThreads). Takes
/// effect on the next search.
void sf_set_threads(void* engine, int threads);

/// Resize the transposition table in megabytes (clears it).
void sf_set_hash(void* engine, int megabytes);

/* ---- Board API ----
 *
 * Squares are 0..63 with a1=0, b1=1, ..., h8=63 (Stockfish encoding).
 * Pieces: 0 = empty, 1..6 = white P N B R Q K, 9..14 = black P N B R Q K
 * (Stockfish's Piece encoding).
 * Moves are UCI strings: "e2e4", promotions "e7e8q".
 *
 * Board handles are NOT thread-safe; use one handle per thread.
 */

/// Status bits returned by sf_board_status.
#define SF_BOARD_IN_CHECK     1
#define SF_BOARD_CHECKMATE    2
#define SF_BOARD_STALEMATE    4

/// Create a board in the standard start position. NULL on allocation failure.
void* sf_board_create();

/// Set the board from a FEN (standard 8x8 only, not Chess960). Returns 0 on
/// success, nonzero on error (leaves the board in the start position).
int sf_board_set_fen(void* board, const char* fen);

/// Destroy a board.
void sf_board_destroy(void* board);

/// Write the canonical FEN into buf (always NUL-terminated if len > 0).
/// Returns the number of characters written, excluding NUL.
int sf_board_fen(void* board, char* buf, int len);

/// Side to move: 0 = white, 1 = black.
int sf_board_side(void* board);

/// Piece on a square (0..63): 0 = empty, 1..6 = white P N B R Q K,
/// 9..14 = black P N B R Q K. -1 if the board or square is invalid.
int sf_board_piece(void* board, int square);

/// En-passant target square, or -1 if none.
int sf_board_ep_square(void* board);

/// Fill out[] (each entry at least 8 bytes) with the UCI strings of all
/// legal moves, in generation order. Returns the number of moves written
/// (min(count, max)), or -1 on error. Does not modify the board.
int sf_board_legal_moves(void* board, char out[][8], int max);

/// Check whether a UCI move is legal in the current position. 1 = legal,
/// 0 = illegal, -1 on parse error.
int sf_board_is_legal(void* board, const char* uci);

/// Make a UCI move. Returns 0 on success, 1 if the move is illegal or
/// unparseable (board unchanged), -1 on bad arguments.
int sf_board_make(void* board, const char* uci);

/// Undo the most recent sf_board_make. Returns 0 on success, nonzero if
/// there is no move to undo.
int sf_board_undo(void* board);

/// Squares attacking `square`, by side `by_black` (0 = white, 1 = black).
/// Fills squares[] with square indices (0..63); returns the count written
/// (min(count, max)), or -1 on error.
int sf_board_attackers(void* board, int square, int by_black, int* squares, int max);

/// Bitwise OR of SF_BOARD_IN_CHECK / SF_BOARD_CHECKMATE / SF_BOARD_STALEMATE,
/// or -1 on error.
int sf_board_status(void* board);

/// The side's king square, or -1 on error (positions are validated, so a
/// king always exists).
int sf_board_king_square(void* board, int side);

/// Bitmask of all squares attacked by `side`'s pawns (bit `s` set = square
/// s attacked). 0 on error.
unsigned long long sf_board_pawn_attacks(void* board, int side);

/// Bitmask of squares attacked by the piece `piece_code` (0 = empty,
/// 1..6 = white P N B R Q K, 9..14 = black) placed on `square`, using the
/// position's occupancy for sliders (pawns ignore occupancy). 0 on error.
unsigned long long sf_board_attacks_from(void* board, int square, int piece_code);

/// Static exchange evaluation of the UCI move: 1 if the move's SEE value is
/// at least `threshold`, 0 if not or the move is illegal/unparseable.
/// Threshold is in Stockfish Value units (pawn = 208, knight = 781,
/// bishop = 825, rook = 1276, queen = 2538).
int sf_board_see_ge(void* board, const char* uci, int threshold);

#ifdef __cplusplus
}
#endif

#endif /* SF_SHIM_H */
