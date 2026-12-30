# chess-reviewer-engine

[![CI](https://github.com/athieman/chess-reviewer-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/athieman/chess-reviewer-engine/actions/workflows/ci.yml)

Chess analysis engine for the Chess Analyzer iOS app. **Stockfish 19** is the
single chess authority — search, move generation, legality, attacks, and game
status — reached through a small C shim over Stockfish's internal C++ API.
This crate adds safe Rust types (`Board`, `Move`, `Square`, `Piece`, `Side`),
move classification, and plain-language explanations.

GPL-3.0-only. Stockfish is Copyright (C) the Stockfish developers
(see [official-stockfish/Stockfish](https://github.com/official-stockfish/Stockfish)),
pinned to tag `sf_19`.

## Layout

- `shim/sf_shim.{h,cpp}` — C API over Stockfish: search (`sf_create` /
  `sf_search_limits`) and board (`sf_board_*`: FEN, pieces, legal moves,
  make/undo, attackers, SEE, check/mate/stalemate).
- `shim/build.sh` — compiles Stockfish + shim into static libs for host and
  iOS (used by the C test harnesses). Stockfish's Makefile is desktop-only,
  so sources are compiled directly with clang++ per slice.
- `shim/build_dylibs.sh` — builds the **dotprod / baseline-NEON dylib pair**
  the Rust layer loads at runtime.
- `src/shim_api.rs` — runtime dispatch: `dlopen`s the dylib matching the CPU
  (`is_aarch64_feature_detected!("dotprod")` → dp, else base) and resolves
  every entry point through a function table. Stockfish is never statically
  linked, so one app binary runs on every device and picks the fast path
  automatically.
- `src/board.rs` — safe Rust wrapper with the engine's own types.
- `src/board_ffi.rs` / `src/engine.rs` — entry points via the dispatch table.
- `src/ffi.rs` — the UniFFI surface for native apps.
- `src/analysis/` — classification, book, PGN, explainer, tactics, pipeline,
  position cache.

## Building

Requires a Stockfish source checkout (clone of official-stockfish/Stockfish
at tag `sf_19`, network downloaded with its `scripts/net.sh`):

```sh
export SF_SRC=~/Developer/stockfish-19     # default: ../../stockfish-19
shim/build_dylibs.sh                        # host dylibs (dp + base)
cargo test                                  # dlopens the dylibs at runtime
```

- `SF_DYLIB_DIR` overrides where the dylibs are looked for at compile time;
  `CAE_SF_DYLIB_DIR` overrides it at runtime (the iOS app points this at its
  bundle's framework directory).
- `SF_NET` / `SF_SRC` locate the NNUE network, which is embedded into the
  library at compile time and extracted once per install.

## Testing

`shim/sf_board_test.c` validates the shim directly against a static build;
the Rust tests (`cargo test`) plus `tests/corpus.rs` (canonical perft sweep
over 126 positions, engine sanity, end-to-end `analyze_game`) exercise the
dylib path. Set `PERFT_DEEP=1` for the depth-5 perft sweep.

`tests/golden_classification.rs` snapshots fully scripted games (moves,
FENs, per-position evals) to `tests/goldens/*.json` and pins the resulting
classifications, WPA accuracies, key moments, and theory deviation. Because
the pipeline is pure, the snapshots are deterministic and machine-
independent. After an INTENTIONAL classification change, regenerate and
review the diff:

```sh
BLESS_GOLDEN=1 cargo test --test golden_classification
```

## Classification at a glance

- **Bands** (`src/analysis/classification.rs`): centipawn-loss bands for
  Excellent/Good/Inaccuracy/Mistake/Blunder, win-loss-swing and still-winning
  overrides, and a strict Brilliant rule: a quiet engine-best move that
  sacrifices a piece or more (≥300cp), stays ≥+20cp ahead after the
  opponent's best reply, and beats the second-best move by ≥100cp (necessity,
  measured by a restricted second search the pipeline runs for brilliant-
  shaped positions only).
- **Per-side accuracy** is win-proportion based (the mean win probability
  thrown away per judged move, through `wpa_accuracy_percent`), like
  chess.com. Per-move quality icons remain centipawn-based (`cp_loss`).
- **Key moments** (`GameAnalysis.key_moments`): the top few judged moves by
  win-probability swing, plus **theory deviation**
  (`GameAnalysis.theory_deviation_ply`): the first move played out of book
  from a book-covered position.

## Notes

- Stockfish records the FEN en-passant square only when an ep capture is
  actually legal, and rejects illegitimate positions (e.g. side giving check
  while to move). Both behaviors are load-bearing, not bugs.
- `Position::init()` must run exactly once process-wide: the shim gates all
  initialization through a single shared `call_once` (running it concurrently
  from the board and search APIs deadlocks).
- Stockfish's internal C++ API is undocumented and unstable; the shim is
  pinned to `sf_19` and re-validated (perft + test suite) on every upgrade.
- Stockfish 19 formats non-decisive scores through a material-dependent
  transform (`UCIEngine::to_cp`), which can emit absurd "centipawn" values
  in material-sparse positions (observed +9165cp in a five-pawn endgame,
  where the true standing was roughly a pawn). The shim clamps non-mate
  scores to ±3000cp in `extract()` so downstream centipawn-loss maths
  (classification bands, accuracy) stays meaningful. A regression test
  covers the scale invariant.