#!/bin/sh
# Build the Stockfish 19 shim static library for host (macOS) and iOS.
#
# Stockfish's own Makefile targets desktop OSes and probes the host, so we
# compile its sources directly with clang++ per slice — which is also how the
# iOS slices get built. main.cpp is excluded (it owns main()); the universal/
# entry files are excluded (they are for macOS universal-binary slices and
# need x86/Linux). The NNUE network is passed at runtime via sf_create's
# net_file argument, so no universal-binary embedding is needed.
#
# SF_SRC points at a Stockfish source checkout (a clone of
# official-stockfish/Stockfish at the pinned tag). Default: ../stockfish-19
# next to this repo.
set -e
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SF_SRC="${SF_SRC:-$REPO/../../stockfish-19}"
if [ ! -f "$SF_SRC/src/engine.cpp" ]; then
    echo "Stockfish sources not found at $SF_SRC (set SF_SRC)" >&2
    exit 1
fi

# Compile from inside the Stockfish tree with relative source paths: the
# absolute-path variant blows BSD xargs' command-line limit.
cd "$SF_SRC"
SRC=src
SRCS=$(find "$SRC" -name '*.cpp' ! -name 'main.cpp' ! -path '*/universal/*' | tr '\n' ' ')
# NNUE_EMBEDDING_OFF: the net is supplied at runtime via sf_create's
# net_file path; embedding it would bloat every static lib by ~98MB.
COMMON="-std=c++17 -O3 -DNDEBUG -DNNUE_EMBEDDING_OFF -I$SRC -I$SRC/nnue -I$SRC/syzygy"
OUT="$REPO/shim/build"
mkdir -p "$OUT"

build_slice() {
    name=$1; shift
    objdir="$OUT/$name"
    rm -rf "$objdir"    # stale objects from failed runs would double-link
    mkdir -p "$objdir"
    echo "==> $name"
    CMD="clang++ $COMMON $*"
    export CMD objdir
    printf '%s\n' $SRCS "$REPO/shim/sf_shim.cpp" | \
        xargs -P 8 -I{} sh -c '$CMD -c "{}" -o "$objdir/$(echo "{}" | tr / _).o"'
    rm -f "$OUT/libsf_$name.a"    # ar merges into existing archives otherwise
    ar rcs "$OUT/libsf_$name.a" "$objdir"/*.o
    echo "    -> $OUT/libsf_$name.a"
}

# Host (Apple Silicon) — NEON SIMD path.
build_slice host_arm64 -DUSE_NEON -target arm64-apple-macos13.0

# iOS simulator (arm64) and device (arm64). Baseline NEON: Stockfish picks
# SIMD at compile time, and a dotprod build would SIGILL on pre-A13 iPads.
SIM_SDK=$(xcrun --sdk iphonesimulator --show-sdk-path)
DEV_SDK=$(xcrun --sdk iphoneos --show-sdk-path)
build_slice ios_sim_arm64 -DUSE_NEON -target arm64-apple-ios16.0-simulator -isysroot "$SIM_SDK"
build_slice ios_dev_arm64 -DUSE_NEON -target arm64-apple-ios16.0 -isysroot "$DEV_SDK"

echo "built:"
ls -la "$OUT"/*.a