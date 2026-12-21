/*
 * Test harness for the sf_shim Board API (P1). Validates against known
 * positions, statuses, attackers, and perft node counts.
 *
 * Build (host):
 *   clang++ -std=c++17 -O2 -I src -I src/nnue shim/sf_board_test.c \
 *       shim/build/libsf_host_arm64.a -o shim/build/sf_board_test -lpthread
 *
 * Usage: sf_board_test [perft_depth]   (default 4, max useful 6)
 *
 * License: GPL-3.0.
 */
#include "sf_shim.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static int failures = 0;
static int checks = 0;

#define CHECK(cond, ...)                                  \
    do {                                                  \
        checks++;                                         \
        if (!(cond)) {                                    \
            failures++;                                   \
            printf("FAIL (%s:%d): ", __FILE__, __LINE__);\
            printf(__VA_ARGS__);                          \
            printf("\n");                                 \
        }                                                 \
    } while (0)

static const char* START =
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

static void expect_fen(void* b, const char* want, const char* what) {
    char got[128];
    sf_board_fen(b, got, sizeof(got));
    CHECK(strcmp(got, want) == 0, "%s: fen\n  got:  %s\n  want: %s", what, got, want);
}

/* perft over the shim's string-based make/undo — slow but validates the
 * full round trip (generation, UCI encoding, parsing, legality, do/undo). */
static long perft(void* b, int depth) {
    char moves[256][8];
    int n = sf_board_legal_moves(b, moves, 256);
    if (depth <= 1) return n;
    long total = 0;
    for (int i = 0; i < n; i++) {
        if (sf_board_make(b, moves[i]) != 0) {
            printf("FAIL: perft make(%s) failed\n", moves[i]);
            exit(1);
        }
        total += perft(b, depth - 1);
        sf_board_undo(b);
    }
    return total;
}

int main(int argc, char** argv) {
    int perft_depth = argc > 1 ? atoi(argv[1]) : 4;

    void* b = sf_board_create();
    CHECK(b != NULL, "board create");
    if (!b) return 1;

    /* --- start position basics --- */
    expect_fen(b, START, "start");
    CHECK(sf_board_side(b) == 0, "start side white");
    CHECK(sf_board_piece(b, 12) == 1, "e2 is white pawn");   /* e2 = 4 + 8 */
    CHECK(sf_board_piece(b, 4) == 6, "e1 is white king");
    CHECK(sf_board_piece(b, 60) == 14, "e8 is black king");
    CHECK(sf_board_piece(b, 0) == 4, "a1 is white rook");
    CHECK(sf_board_piece(b, 56) == 12, "a8 is black rook");
    CHECK(sf_board_piece(b, 27) == 0, "d4 empty");
    CHECK(sf_board_ep_square(b) == -1, "no ep square in start");

    char moves[256][8];
    int n = sf_board_legal_moves(b, moves, 256);
    CHECK(n == 20, "start legal moves == 20 (got %d)", n);
    CHECK(sf_board_is_legal(b, "e2e4") == 1, "e2e4 legal");
    CHECK(sf_board_is_legal(b, "g1f3") == 1, "g1f3 legal");
    CHECK(sf_board_is_legal(b, "e2e5") == 0, "e2e5 illegal");
    CHECK(sf_board_is_legal(b, "h1h3") == 0, "h1h3 illegal (blocked)");
    CHECK(sf_board_is_legal(b, "z9z9") == -1, "garbage move parse error");
    CHECK(sf_board_status(b) == 0, "start status clean");

    /* --- illegal make leaves state unchanged --- */
    CHECK(sf_board_make(b, "e2e5") == 1, "illegal make returns 1");
    expect_fen(b, START, "after illegal make");

    /* --- make / undo round trip --- */
    CHECK(sf_board_make(b, "e2e4") == 0, "make e2e4");
    expect_fen(b, "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1",
             "after e2e4");
    CHECK(sf_board_side(b) == 1, "black to move");
    // Stockfish records the ep square only when an ep capture is actually
    // legal (needed for correct Zobrist keys); after 1.e4 no black pawn can
    // capture on e3, so there is none.
    CHECK(sf_board_ep_square(b) == -1, "no legal ep capture after 1.e4");
    CHECK(sf_board_undo(b) == 0, "undo e2e4");
    expect_fen(b, START, "after undo");
    CHECK(sf_board_undo(b) == 1, "undo with empty history");

    /* --- longer line: 1.e4 e5 2.Nf3 Nc6 3.Bc4 --- */
    const char* line[] = {"e2e4", "e7e5", "g1f3", "b8c6", "f1c4"};
    for (int i = 0; i < 5; i++)
        CHECK(sf_board_make(b, line[i]) == 0, "line move %s", line[i]);
    CHECK(sf_board_side(b) == 1, "black to move after 3.Bc4");
    CHECK(sf_board_piece(b, 5 + 2 * 8) == 2, "f3 white knight");
    CHECK(sf_board_piece(b, 2 + 5 * 8) == 10, "c6 black knight");
    CHECK(sf_board_piece(b, 2 + 3 * 8) == 3, "c4 white bishop");
    while (sf_board_undo(b) == 0) {}
    expect_fen(b, START, "after unwinding line");

    /* --- en passant: recorded only with a legal ep capture --- */
    const char* ep_line[] = {"e2e4", "d7d5", "e4e5", "f7f5"};
    for (int i = 0; i < 4; i++)
        CHECK(sf_board_make(b, ep_line[i]) == 0, "ep line move %s", ep_line[i]);
    CHECK(sf_board_ep_square(b) == 5 + 5 * 8, "ep square f6");
    CHECK(sf_board_is_legal(b, "e5f6") == 1, "ep capture e5xf6 legal");
    CHECK(sf_board_make(b, "e5f6") == 0, "make ep capture");
    CHECK(sf_board_piece(b, 5 + 5 * 8) == 1, "f6 white pawn");
    CHECK(sf_board_piece(b, 4 + 4 * 8) == 0, "e5 vacated");
    CHECK(sf_board_piece(b, 5 + 4 * 8) == 0, "f5 pawn captured");
    while (sf_board_undo(b) == 0) {}
    expect_fen(b, START, "after unwinding ep line");

    /* --- check / mate / stalemate --- */
    CHECK(sf_board_set_fen(b, "4k3/8/8/8/8/8/4R3/4K3 b - - 0 1") == 0, "set check fen");
    CHECK(sf_board_status(b) == SF_BOARD_IN_CHECK, "black in check");

    CHECK(sf_board_set_fen(b, "6k1/5ppp/8/8/8/8/8/R6K w - - 0 1") == 0, "set mate fen");
    CHECK(sf_board_status(b) == 0, "mate-in-1 not yet mate");
    CHECK(sf_board_make(b, "a1a8") == 0, "Ra8#");
    CHECK(sf_board_status(b) == (SF_BOARD_IN_CHECK | SF_BOARD_CHECKMATE), "Ra8# mate");

    CHECK(sf_board_set_fen(b, "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1") == 0, "set stalemate fen");
    CHECK(sf_board_status(b) == SF_BOARD_STALEMATE, "stalemate");

    /* --- promotion --- */
    CHECK(sf_board_set_fen(b, "8/6P1/8/8/8/8/6k1/4K3 w - - 0 1") == 0, "set promo fen");
    CHECK(sf_board_is_legal(b, "g7g8q") == 1, "g8Q legal");
    CHECK(sf_board_is_legal(b, "g7g8n") == 1, "g8N legal");
    CHECK(sf_board_is_legal(b, "g7g8") == 0, "plain g7g8 illegal");
    CHECK(sf_board_make(b, "g7g8q") == 0, "make g8Q");
    CHECK(sf_board_piece(b, 6 + 7 * 8) == 5, "g8 white queen");

    /* --- castling: Stockfish encodes king->rook internally; the shim must
     * expose canonical UCI king->king-square in both directions --- */
    CHECK(sf_board_set_fen(b, "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1") == 0, "set castle fen");
    CHECK(sf_board_is_legal(b, "e1g1") == 1, "O-O legal");
    CHECK(sf_board_is_legal(b, "e1c1") == 1, "O-O-O legal");
    CHECK(sf_board_make(b, "e1g1") == 0, "make O-O");
    expect_fen(b, "r3k2r/8/8/8/8/8/8/R4RK1 b kq - 1 1", "after O-O");
    CHECK(sf_board_undo(b) == 0, "undo O-O");
    CHECK(sf_board_make(b, "e1c1") == 0, "make O-O-O");
    expect_fen(b, "r3k2r/8/8/8/8/8/8/2KR3R b kq - 1 1", "after O-O-O");

    /* --- attackers --- */
    /* d4 attacked by black pawn e5 (down-capture) and white queen d1
     * (open d-file: d2/d3 empty) */
    CHECK(sf_board_set_fen(b, "4k3/8/8/4p3/8/8/8/3QK3 w - - 0 1") == 0, "set attack fen");
    int sqs[16];
    int na = sf_board_attackers(b, 27, 1, sqs, 16); /* d4, by black */
    CHECK(na == 1 && sqs[0] == 4 + 4 * 8, "d4 attacked by black x1 (e5), got %d [%d]", na, na > 0 ? sqs[0] : -1);
    na = sf_board_attackers(b, 27, 0, sqs, 16); /* d4, by white */
    CHECK(na == 1 && sqs[0] == 3, "d4 attacked by white x1 (d1), got %d [%d]", na, na > 0 ? sqs[0] : -1);
    CHECK(sf_board_attackers(b, 27, 1, sqs, 0) == 0, "attackers max=0 -> 0");
    /* multi-attacker: rook a2 and queen b2 both hit a1 */
    CHECK(sf_board_set_fen(b, "4k3/8/8/8/8/8/RQ6/4K3 w - - 0 1") == 0, "set rook fen");
    na = sf_board_attackers(b, 0, 0, sqs, 16);
    CHECK(na == 2, "a1 attacked by white x2, got %d", na);
    CHECK((sqs[0] == 8 && sqs[1] == 9) || (sqs[0] == 9 && sqs[1] == 8),
          "a1 attackers are a2(8) and b2(9), got %d %d", sqs[0], sqs[1]);

    /* --- king squares / pawn attacks / hypothetical attacks / SEE --- */
    CHECK(sf_board_set_fen(b, START) == 0, "reset to start");
    CHECK(sf_board_king_square(b, 0) == 4, "white king e1");
    CHECK(sf_board_king_square(b, 1) == 60, "black king e8");
    CHECK(sf_board_pawn_attacks(b, 0) == 0xFFULL << 16, "white pawns attack rank 3");
    CHECK(sf_board_pawn_attacks(b, 1) == 0xFFULL << 40, "black pawns attack rank 6");

    CHECK(sf_board_set_fen(b, "4k3/8/8/8/8/8/8/R3K3 w - - 0 1") == 0, "set lone rook fen");
    unsigned long long am = sf_board_attacks_from(b, 0, 4); /* white Ra1 */
    CHECK((am & (1ULL << 8)) != 0, "Ra1 attacks a2");
    CHECK((am & (1ULL << 56)) != 0, "Ra1 attacks a8");
    CHECK((am & (1ULL << 3)) != 0, "Ra1 attacks d1");
    CHECK((am & (1ULL << 5)) == 0, "Ra1 stopped by king on e1");

    CHECK(sf_board_set_fen(b, START) == 0, "reset to start");
    am = sf_board_attacks_from(b, 3, 4); /* hypothetical white Rd1 */
    CHECK((am & (1ULL << 11)) != 0, "Rd1 attacks d2");
    CHECK((am & (1ULL << 19)) == 0, "Rd1 blocked before d3 by own pawn");

    /* SEE: Qxd3 into a rook-defended square is an even exchange */
    CHECK(sf_board_set_fen(b, "3rk3/8/8/8/8/3q4/3Q4/4K3 w - - 0 1") == 0, "set see fen");
    CHECK(sf_board_see_ge(b, "d2d3", 0) == 1, "Qxd3 see >= 0");
    CHECK(sf_board_see_ge(b, "d2d3", 1) == 0, "Qxd3 see < 1");
    CHECK(sf_board_see_ge(b, "d2d9", 1) == 0, "garbage move see -> 0");

    /* --- bad FEN is rejected and board stays sane --- */
    CHECK(sf_board_set_fen(b, "not a fen") == 1, "bad fen rejected");
    expect_fen(b, START, "after bad fen");
    CHECK(sf_board_set_fen(b, "8/8/8/8/8/8/8/8 w - - 0 1") == 1, "no-kings fen rejected");
    expect_fen(b, START, "after no-kings fen");

    /* --- perft (canonical startpos values, chessprogramming.org) --- */
    const long expected[] = {0, 20, 400, 8902, 197281, 4865609, 119060324};
    if (perft_depth >= 1 && perft_depth <= 6) {
        expect_fen(b, START, "before perft");
        long t0 = clock();
        long got = perft(b, perft_depth);
        long want = expected[perft_depth];
        CHECK(got == want, "perft(%d) = %ld (want %ld)", perft_depth, got, want);
        printf("perft(%d) = %ld in %ld ms\n", perft_depth, got, (clock() - t0) * 1000 / CLOCKS_PER_SEC);
    }
    expect_fen(b, START, "after perft (state restored)");

    sf_board_destroy(b);

    printf("%s: %d checks, %d failures\n", failures ? "FAILED" : "PASS", checks, failures);
    return failures ? 1 : 0;
}