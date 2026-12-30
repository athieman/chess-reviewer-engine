/*
 * C shim over Stockfish 19's search Engine (see sf_shim.h).
 * GPL-3.0, matching Stockfish.
 */
#include "sf_shim.h"

#include "attacks.h"
#include "engine.h"
#include "misc.h"
#include "movegen.h"
#include "position.h"
#include "score.h"
#include "search.h"
#include "types.h"

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <sstream>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <type_traits>

using namespace Stockfish;

namespace {

struct ShimEngine {
    std::unique_ptr<Engine> engine;
    std::mutex mtx;
    std::string bestmove;
    Score score;
    bool haveScore = false;
    int depth = 0;
    unsigned long long nodes = 0;
    unsigned long long time_ms = 0;
};

/// Translate a Stockfish Score into the shim's (score_cp, mate_in) pair,
/// mirroring UCIEngine::format_score's conventions.
void extract(const Score& s, SFSearchResult& out) {
    s.visit([&](const auto& sc) {
        using T = std::decay_t<decltype(sc)>;
        if constexpr (std::is_same_v<T, Score::Mate>) {
            out.mate_in = (sc.plies > 0 ? (sc.plies + 1) : sc.plies) / 2;
            out.score_cp = out.mate_in > 0 ? 30000 : -30000;
        } else if constexpr (std::is_same_v<T, Score::Tablebase>) {
            out.score_cp = (sc.win ? 20000 : -20000) - sc.plies;
        } else {
            // Stockfish 19 formats non-decisive scores through a material-
            // scaled transform (UCIEngine::to_cp). In material-sparse
            // positions the scale factor shrinks and a near-win internal
            // score can format as an absurd "centipawn" value — observed
            // +9165cp in a 5-pawn endgame where the true standing was
            // roughly a pawn. Those values poison the centipawn-loss
            // classification bands downstream, so clamp to a range where
            // cp-loss maths stays meaningful (a queen up is ~+1000cp; a
            // genuine crush is reported as mate through the Mate branch).
            constexpr int CLAMP_CP = 3000;
            out.score_cp = std::clamp(sc.value, -CLAMP_CP, CLAMP_CP);
        }
    });
}

// Stockfish initializes its global attack tables and position state once
// at startup (main.cpp does this before constructing the Engine). Without
// it, movegen and evaluation run on zeroed tables and the search prunes
// everything — garbage moves at impossible depths.
//
// ONE shared call_once gate for every entry point: Position::init() is not
// safe to run concurrently, and separate per-API flags would let a board
// call and an engine call execute it at the same time (observed: both
// threads deadlocked inside Position::init when tests ran in parallel).
void init_stockfish_once() {
    static std::once_flag init;
    std::call_once(init, [] {
        Attacks::init();
        Position::init();
    });
}

}  // namespace

extern "C" {

void* sf_create(const char* net_file, int hash_mb, int threads) {
    (void)hash_mb;    // option plumbing lands with the Rust integration
    (void)threads;    // (engine defaults are fine for the spike)

    init_stockfish_once();

    auto shim = std::make_unique<ShimEngine>();

    // The Engine constructor derives the network directory from the given
    // path's PARENT (it is meant to be the executable's argv0), so pass the
    // full network FILE path — its parent is the directory holding the net.
    // Passing a bare directory made Stockfish look in the wrong place, load
    // no network, and silently evaluate with garbage (the search then prunes
    // everything and returns the first move). An explicit load_network() on
    // top guarantees the network we mean, whatever the constructor defaulted
    // to.
    try {
        shim->engine = (net_file && net_file[0])
            ? std::make_unique<Engine>(std::optional<std::filesystem::path>(
                  std::filesystem::path(net_file)))
            : std::make_unique<Engine>();
    } catch (...) {
        return nullptr;
    }

    Engine& e = *shim->engine;
    // NOTE: no explicit load_network() here. Passing the full net FILE path
    // to the constructor already points binaryDirectory at the network's
    // folder, so the constructor's single default load finds it. A second
    // load_network() re-allocated the 109MB shared-memory replica and broke
    // go()/verify_network() (the search aborted inside go).
    e.set_on_bestmove([shim = shim.get()](std::string_view best, std::string_view) {
        std::lock_guard lock(shim->mtx);
        shim->bestmove.assign(best);
#ifdef SF_SHIM_DEBUG
        fprintf(stderr, "[shim] bestmove=%.*s\n", (int)best.size(), best.data());
#endif
    });
    e.set_on_update_full([shim = shim.get()](const Engine::InfoFull& info) {
        std::lock_guard lock(shim->mtx);
        shim->score = info.score;
        shim->haveScore = true;
        shim->depth = info.depth;
        shim->nodes = info.nodes;
        shim->time_ms = info.timeMs;
#ifdef SF_SHIM_DEBUG
        fprintf(stderr, "[shim] update depth=%d\n", info.depth);
#endif
    });
    // Stockfish calls these unconditionally during a search; the shim
    // ignores them but they must be set or the search aborts with
    // std::bad_function_call.
    e.set_on_start([] {});
    e.set_on_update_no_moves([](const Engine::InfoShort&) {});
    e.set_on_iter([](const Engine::InfoIter&) {});
    e.set_on_verify_network([](std::string_view) {});

    return shim.release();
}

void sf_destroy(void* p) {
    delete static_cast<ShimEngine*>(p);
}

int sf_set_position(void* p, const char* fen) {
    auto* shim = static_cast<ShimEngine*>(p);
    if (!shim || !shim->engine || !fen) return 1;
    return shim->engine->set_position(fen, {}).has_value() ? 0 : 1;
}

SFSearchResult sf_search(void* p, const char* fen, unsigned long long movetime_ms) {
    SFLimits limits{};
    limits.movetime_ms = movetime_ms;
    return sf_search_limits(p, fen, limits);
}

namespace {

/// Core search shared by sf_search_limits and sf_search_moves: sets the
/// position, runs go(), waits, and translates the result. A non-empty
/// `searchmoves` whitelists the root moves (LimitsType::searchmoves);
/// Stockfish falls back to every legal move when the list ends up empty.
SFSearchResult search_core(ShimEngine* shim, const char* fen, SFLimits limits,
                           const std::vector<std::string>& searchmoves) {
    SFSearchResult out{};
    if (!shim || !shim->engine || !fen) return out;

    {
        std::lock_guard lock(shim->mtx);
        shim->bestmove.clear();
        shim->haveScore = false;
        shim->depth = 0;
        shim->nodes = 0;
        shim->time_ms = 0;
    }
    if (shim->engine->set_position(fen, {}).has_value()) {
#ifdef SF_SHIM_DEBUG
        fprintf(stderr, "[shim] set_position FAILED\n");
#endif
        return out;
    }
#ifdef SF_SHIM_DEBUG
    fprintf(stderr, "[shim] position set\n");
#endif

    Search::LimitsType lim;
    lim.movetime = limits.movetime_ms;
    lim.depth = limits.depth; // 0 = unlimited (Stockfish default)
    lim.nodes = limits.nodes;
    // The UCI parser sets startTime to the clock at go(); leaving it 0
    // makes time management compute elapsed time against the epoch and
    // the search never terminates. Mirror what UCIEngine::go does.
    lim.startTime = now();
    // Lowercase: Stockfish's UCIEngine::to_move matches lowercase UCI.
    for (std::string m : searchmoves) {
        std::transform(m.begin(), m.end(), m.begin(),
                       [](unsigned char c) { return std::tolower(c); });
        lim.searchmoves.push_back(std::move(m));
    }
#ifdef SF_SHIM_DEBUG
    auto t0 = std::chrono::steady_clock::now();
#endif
    shim->engine->go(lim);
#ifdef SF_SHIM_DEBUG
    fprintf(stderr, "[shim] after go\n");
#endif
    shim->engine->wait_for_search_finished();
#ifdef SF_SHIM_DEBUG
    fprintf(stderr, "[shim] after wait\n");
    fprintf(stderr, "[shim] search took %lldms\n",
            (long long)std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - t0).count());
#endif

    std::lock_guard lock(shim->mtx);
    std::strncpy(out.bestmove, shim->bestmove.c_str(), sizeof(out.bestmove) - 1);
    out.depth = shim->depth;
    out.nodes = shim->nodes;
    out.time_ms = shim->time_ms;
    if (shim->haveScore) extract(shim->score, out);
    return out;
}

}  // namespace

SFSearchResult sf_search_limits(void* p, const char* fen, SFLimits limits) {
    return search_core(static_cast<ShimEngine*>(p), fen, limits, {});
}

SFSearchResult sf_search_moves(void* p, const char* fen, SFLimits limits,
                               const char* const* moves, int move_count) {
    std::vector<std::string> searchmoves;
    if (moves && move_count > 0) {
        searchmoves.reserve(move_count);
        for (int i = 0; i < move_count; ++i) {
            if (moves[i] && moves[i][0]) searchmoves.emplace_back(moves[i]);
        }
    }
    return search_core(static_cast<ShimEngine*>(p), fen, limits, searchmoves);
}

void sf_stop(void* p) {
    auto* shim = static_cast<ShimEngine*>(p);
    if (shim && shim->engine) shim->engine->stop();
}

void sf_set_threads(void* p, int threads) {
    auto* shim = static_cast<ShimEngine*>(p);
    if (!shim || !shim->engine || threads < 1) return;
    Engine& e = *shim->engine;
    int clamped = std::min(threads, MaxThreads);
    // OptionsMap's operator[] is const-only; options are set through the
    // UCI setoption path. The stream must be positioned AFTER the
    // "setoption" token (UCIEngine consumes the token before calling).
    std::istringstream ss(std::string("name Threads value ") + std::to_string(clamped));
    e.get_options().setoption(ss);
    e.resize_threads();
}

void sf_set_hash(void* p, int megabytes) {
    auto* shim = static_cast<ShimEngine*>(p);
    if (!shim || !shim->engine || megabytes <= 0) return;
    shim->engine->set_tt_size(static_cast<usize>(megabytes));
}

/* ---- Board API (P1) ---- */

namespace {

struct ShimBoard {
    Position pos;
    // Deque (not vector): element addresses must stay stable, because the
    // Position keeps a raw StateInfo* and do_move/undo_move re-point it at
    // neighbors. A vector push_back would invalidate that pointer.
    std::deque<StateInfo> states;
    std::deque<Move>      moves;
};

// One-time global init — the shared gate, same as sf_create.
void board_init_once() {
    init_stockfish_once();
}

constexpr const char* kStartFen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

// Parse a UCI move string: "abcd" or "abcdq/r/b/n" (promotion piece is
// required by UCI for promotions). Plain moves get promo == NO_PIECE_TYPE.
bool parse_uci(const char* uci, Square& from, Square& to, PieceType& promo) {
    if (!uci) return false;
    const unsigned char a0 = (unsigned char)uci[0], a1 = (unsigned char)uci[1];
    const unsigned char a2 = (unsigned char)uci[2], a3 = (unsigned char)uci[3];
    if (a0 < 'a' || a0 > 'h' || a1 < '1' || a1 > '8') return false;
    if (a2 < 'a' || a2 > 'h' || a3 < '1' || a3 > '8') return false;
    from = make_square(File(a0 - 'a'), Rank(a1 - '1'));
    to   = make_square(File(a2 - 'a'), Rank(a3 - '1'));
    switch (uci[4]) {
        case '\0': promo = NO_PIECE_TYPE; break;
        case 'q':  promo = QUEEN;  break;
        case 'r':  promo = ROOK;   break;
        case 'b':  promo = BISHOP; break;
        case 'n':  promo = KNIGHT; break;
        default:   return false;
    }
    return true;
}

// Stockfish encodes castling as a CASTLING-typed move from the king square
// to the ROOK square (e.g. e1->h1); UCI — and everything above the shim —
// speaks the canonical king->king-square form (e1->g1). Translate.
Square castling_king_to(const Move& m) {
    return file_of(m.to_sq()) > file_of(m.from_sq())
               ? Square(m.from_sq() + 2)   // king side: rook h1 -> king g1
               : Square(m.from_sq() - 2);  // queen side: rook a1 -> king c1
}

// Does a generated legal move match the requested from/to/promotion? A
// requested promotion must match a generated PROMOTION move of the same
// piece; a plain request must match a non-promotion move. Castling moves
// match on their canonical king destination.
bool move_matches(const Move& lm, Square from, Square to, PieceType promo) {
    if (lm.type_of() == CASTLING) {
        return lm.from_sq() == from && castling_king_to(lm) == to;
    }
    if (lm.from_sq() != from || lm.to_sq() != to) return false;
    if (promo == NO_PIECE_TYPE) return lm.type_of() != PROMOTION;
    return lm.type_of() == PROMOTION && lm.promotion_type() == promo;
}

int status_of(Position& pos) {
    int s = 0;
    if (pos.checkers() != 0) s |= SF_BOARD_IN_CHECK;
    if (MoveList<LEGAL>(pos).size() == 0) {
        if (pos.checkers() != 0)
            s |= SF_BOARD_CHECKMATE;
        else
            s |= SF_BOARD_STALEMATE;
    }
    return s;
}

}  // namespace

void* sf_board_create() {
    board_init_once();
    auto* b = new (std::nothrow) ShimBoard();
    if (!b) return nullptr;
    b->states.emplace_back();
    if (b->pos.set(kStartFen, false, &b->states.front())) {
        delete b;
        return nullptr;
    }
    return b;
}

// Restore the start position. Used after a failed FEN set: Position::set
// mutates board state before validating, so a rejected FEN can leave the
// position half-updated (observed: garbage boards like "n7/8/... w - a1").
// A fresh set() fully re-initializes, so this always recovers.
void reset_to_start(ShimBoard* b) {
    b->states.clear();
    b->moves.clear();
    b->states.emplace_back();
    b->pos.set(kStartFen, false, &b->states.front());
}

int sf_board_set_fen(void* p, const char* fen) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !fen) return 1;
    try {
        b->states.clear();
        b->moves.clear();
        b->states.emplace_back();
        if (b->pos.set(std::string(fen), false, &b->states.front())) {
            reset_to_start(b);
            return 1;
        }
        return 0;
    } catch (...) {
        reset_to_start(b);
        return 1;
    }
}

void sf_board_destroy(void* p) {
    delete static_cast<ShimBoard*>(p);
}

int sf_board_fen(void* p, char* buf, int len) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !buf || len <= 0) return -1;
    const std::string fen = b->pos.fen();
    int n = (int)std::min<size_t>(fen.size(), (size_t)len - 1);
    std::memcpy(buf, fen.data(), n);
    buf[n] = '\0';
    return n;
}

int sf_board_side(void* p) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b) return -1;
    return b->pos.side_to_move() == BLACK ? 1 : 0;
}

int sf_board_piece(void* p, int square) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || square < 0 || square >= SQUARE_NB) return -1;
    return (int)b->pos.piece_on(Square(square));
}

int sf_board_ep_square(void* p) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b) return -1;
    const Square s = b->pos.ep_square();
    return s == SQ_NONE ? -1 : (int)s;
}

int sf_board_legal_moves(void* p, char out[][8], int max) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !out || max < 0) return -1;
    MoveList<LEGAL> list(b->pos);
    int n = 0;
    for (const Move& m : list) {
        if (n >= max) break;
        // Canonical UCI: castling prints as king->king-square, not the
        // internal king->rook encoding.
        const Square to = m.type_of() == CASTLING ? castling_king_to(m) : m.to_sq();
        char buf[8];
        buf[0] = char('a' + file_of(m.from_sq()));
        buf[1] = char('1' + rank_of(m.from_sq()));
        buf[2] = char('a' + file_of(to));
        buf[3] = char('1' + rank_of(to));
        if (m.type_of() == PROMOTION) {
            buf[4] = "nbrq"[m.promotion_type() - KNIGHT];
            buf[5] = '\0';
        } else {
            buf[4] = '\0';
        }
        std::memcpy(out[n], buf, 5);
        n++;
    }
    return n;
}

int sf_board_is_legal(void* p, const char* uci) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !uci) return -1;
    Square from, to;
    PieceType promo;
    if (!parse_uci(uci, from, to, promo)) return -1;
    MoveList<LEGAL> list(b->pos);
    for (const Move& lm : list)
        if (move_matches(lm, from, to, promo))
            return 1;
    return 0;
}

int sf_board_make(void* p, const char* uci) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !uci) return -1;
    Square from, to;
    PieceType promo;
    if (!parse_uci(uci, from, to, promo)) return 1;

    // Match against the legal list so an illegal move never touches state.
    MoveList<LEGAL> list(b->pos);
    for (const Move& lm : list) {
        if (move_matches(lm, from, to, promo)) {
            b->states.emplace_back();
            b->pos.do_move(lm, b->states.back(), nullptr);
            b->moves.push_back(lm);
            return 0;
        }
    }
    return 1;
}

int sf_board_undo(void* p) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || b->moves.empty()) return 1;
    Move m = b->moves.back();
    b->moves.pop_back();
    b->pos.undo_move(m);
    b->states.pop_back();
    return 0;
}

int sf_board_attackers(void* p, int square, int by_black, int* squares, int max) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !squares || max < 0 || square < 0 || square >= SQUARE_NB) return -1;
    Bitboard attackers = b->pos.attackers_to(Square(square)) & b->pos.pieces(by_black ? BLACK : WHITE);
    int n = 0;
    while (attackers && n < max) {
        squares[n++] = (int)pop_lsb(attackers);
    }
    return n;
}

int sf_board_status(void* p) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b) return -1;
    return status_of(b->pos);
}

int sf_board_king_square(void* p, int side) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || (side != 0 && side != 1)) return -1;
    // square<KING> asserts a unique king; set() validates king counts.
    return side ? (int)b->pos.template square<KING>(BLACK)
                : (int)b->pos.template square<KING>(WHITE);
}

unsigned long long sf_board_pawn_attacks(void* p, int side) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || (side != 0 && side != 1)) return 0;
    return side
               ? (unsigned long long)pawn_attacks_bb<BLACK>(b->pos.pieces(BLACK, PAWN))
               : (unsigned long long)pawn_attacks_bb<WHITE>(b->pos.pieces(WHITE, PAWN));
}

unsigned long long sf_board_attacks_from(void* p, int square, int piece_code) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || square < 0 || square >= SQUARE_NB) return 0;
    // Codes 1..6 (white) / 9..14 (black); type = code % 8 in 1..6.
    const int t = piece_code % 8;
    if (piece_code == 0 || t < PAWN || t > KING) return 0;
    const Square s = Square(square); // ={}, not (): the paren form is a function decl
    const bool black = piece_code > 8;
    switch (t) {
        case PAWN:
            return black ? (unsigned long long)pawn_attacks_bb<BLACK>(square_bb(s))
                         : (unsigned long long)pawn_attacks_bb<WHITE>(square_bb(s));
        case KNIGHT:
            return (unsigned long long)Attacks::attacks_bb<KNIGHT>(s, b->pos.pieces());
        case BISHOP:
            return (unsigned long long)Attacks::attacks_bb<BISHOP>(s, b->pos.pieces());
        case ROOK:
            return (unsigned long long)Attacks::attacks_bb<ROOK>(s, b->pos.pieces());
        case QUEEN:
            return (unsigned long long)Attacks::attacks_bb<QUEEN>(s, b->pos.pieces());
        case KING:
            return (unsigned long long)Attacks::attacks_bb<KING>(s, b->pos.pieces());
    }
    return 0;
}

int sf_board_see_ge(void* p, const char* uci, int threshold) {
    auto* b = static_cast<ShimBoard*>(p);
    if (!b || !uci) return 0;
    Square from, to;
    PieceType promo;
    if (!parse_uci(uci, from, to, promo)) return 0;
    MoveList<LEGAL> list(b->pos);
    for (const Move& lm : list) {
        if (move_matches(lm, from, to, promo))
            return b->pos.see_ge(lm, threshold) ? 1 : 0;
    }
    return 0;
}

}  // extern "C"
