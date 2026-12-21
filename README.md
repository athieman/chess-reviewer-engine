# chess-analyzer-engine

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
  `sf_search`) and board (`sf_board_*`: FEN, pieces, legal moves, make/undo,
  attackers, check/mate/stalemate).
- `shim/build.sh` — compiles Stockfish + shim into static libs for host and
  iOS (simulator + device). Stockfish's Makefile is desktop-only, so sources
  are compiled directly with clang++ per slice.
- `shim/build_dylibs.sh` — dotprod / baseline-NEON dylib pair for the
  runtime-CPU-dispatch option.
- `src/board.rs` — safe Rust wrapper with the engine's own types.
- `src/ffi.rs` — raw shim bindings.

## Building

Requires a Stockfish source checkout (clone of official-stockfish/Stockfish
at tag `sf_19`, network downloaded with its `scripts/net.sh`):

```sh
export SF_SRC=~/Developer/stockfish-19     # default: ../stockfish-19
sh shim/build.sh                            # host + iOS static libs
cargo test                                   # links shim/build/libsf_host_arm64.a
```

`SF_SHIM_LIB` overrides which static lib `cargo` links (useful for CI or
pointing at a differently-named slice).

## Testing

`shim/sf_board_test.c` validates the shim directly (run it against
`libsf_host_arm64.a`); the Rust tests port the same expectations and include
canonical perft values (startpos and Kiwipete). Set `PERFT_DEEP=1` for the
119M-node perft(6).

## Notes

- Stockfish records the FEN en-passant square only when an ep capture is
  actually legal, and rejects illegitimate positions (e.g. side giving check
  while to move). Both behaviors are load-bearing, not bugs.
- Stockfish's internal C++ API is undocumented and unstable; the shim is
  pinned to `sf_19` and re-validated (perft + test suite) on every upgrade.