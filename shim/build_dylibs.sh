#!/bin/sh
# Build Stockfish 19 + shim as TWO dylibs for the (b) runtime-dotprod option:
#   libstockfish_dp.dylib    — compiled with USE_NEON_DOTPROD (fast on A13+)
#   libstockfish_base.dylib — baseline NEON (runs everywhere)
# The Rust layer dlopens the one matching the CPU at runtime. Stockfish picks
# SIMD at compile time, so a single binary cannot do this — hence two.
#
# SF_SRC points at a Stockfish source checkout; default ../stockfish-19 next
# to this repo.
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
INC="-I$SRC -I$SRC/nnue -I$SRC/syzygy"
OUT="$REPO/shim/build"
mkdir -p "$OUT"

build_dylib() {
    name=$1; shift
    objdir="$OUT/dylib_$name"
    rm -rf "$objdir"    # stale objects from failed runs would double-link
    mkdir -p "$objdir"
    echo "==> libstockfish_$name.dylib"
    CMD="clang++ -std=c++17 -O3 -DNDEBUG $INC $*"
    export CMD objdir
    printf '%s\n' $SRCS "$REPO/shim/sf_shim.cpp" | \
        xargs -P 8 -I{} sh -c '$CMD -c "{}" -o "$objdir/$(echo "{}" | tr / _).o"'
    clang++ -dynamiclib "$objdir"/*.o -o "$OUT/libstockfish_$name.dylib" \
        -install_name "@rpath/libstockfish_$name.dylib"
    echo "    -> $OUT/libstockfish_$name.dylib"
}

# Host slices for development/testing. The iOS device/simulator dylibs use the
# same flag sets with the iOS SDK at packaging time.
build_dylib dp   -DUSE_NEON=8 -DUSE_NEON_DOTPROD -DUSE_POPCNT -march=armv8.2-a+dotprod -target arm64-apple-macos13.0
build_dylib base -DUSE_NEON=8 -DUSE_POPCNT -target arm64-apple-macos13.0

ls -la "$OUT"/libstockfish_*.dylib