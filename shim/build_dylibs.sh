#!/bin/sh
# Build Stockfish 19 + shim as TWO dylibs per platform for the runtime
# dotprod dispatch option:
#   libstockfish_dp.dylib    — compiled with USE_NEON_DOTPROD (fast on A13+)
#   libstockfish_base.dylib — baseline NEON (runs everywhere)
# The Rust layer dlopens the one matching the CPU at runtime. Stockfish picks
# SIMD at compile time, so a single binary cannot do this — hence two.
#
# Platforms: host (dev/testing) plus iOS device and simulator slices for app
# packaging, each in its own output directory:
#   shim/build/                      host dylibs
#   shim/build/ios_dev/              arm64 device dylibs
#   shim/build/ios_sim/              arm64 simulator dylibs
#
# SF_SRC points at a Stockfish source checkout; default ../../stockfish-19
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
INC="-I$SRC -I$SRC/nnue -I$SRC/syzygy"
OUT="$REPO/shim/build"
mkdir -p "$OUT"

# Stockfish embeds its default NNUE net into every binary via incbin
# (nnue/network.cpp) unless NNUE_EMBEDDING_OFF is defined — that single
# define is the difference between a ~1MB dylib and a ~100MB one. The app
# supplies the net itself (the Rust layer extracts its embedded copy to a
# temp file and passes the path to sf_create), so the dylibs skip it.
NET_FLAG=-DNNUE_EMBEDDING_OFF

# build_dylib <obj-suffix> <out-dir> <name> <compile flags...> -- <link flags...>
# The link step needs the same -target/-isysroot as the compile step; passing
# them separately keeps that explicit (the host default silently matched and
# hid the bug until the iOS slices exposed it).
build_dylib() {
    suffix=$1; outdir=$2; name=$3; shift 3
    # Split args around the "--" separator: compile flags, then link flags.
    compile_flags=""
    link_flags=""
    seen_sep=0
    for arg in "$@"; do
        if [ "$arg" = "--" ]; then
            seen_sep=1
            continue
        fi
        if [ "$seen_sep" -eq 0 ]; then
            compile_flags="$compile_flags $arg"
        else
            link_flags="$link_flags $arg"
        fi
    done
    mkdir -p "$outdir"
    objdir="$OUT/dylib_$suffix"
    rm -rf "$objdir"    # stale objects from failed runs would double-link
    mkdir -p "$objdir"
    echo "==> $outdir/libstockfish_$name.dylib"
    CMD="clang++ -std=c++17 -O3 -DNDEBUG $NET_FLAG $INC $compile_flags"
    export CMD objdir
    printf '%s\n' $SRCS "$REPO/shim/sf_shim.cpp" | \
        xargs -P 8 -I{} sh -c '$CMD -c "{}" -o "$objdir/$(echo "{}" | tr / _).o"'
    # shellcheck disable=SC2086
    clang++ -dynamiclib $link_flags "$objdir"/*.o -o "$outdir/libstockfish_$name.dylib" \
        -install_name "@rpath/libstockfish_$name.dylib"
    echo "    -> $outdir/libstockfish_$name.dylib"
}

# Host slices for development/testing.
build_dylib host_dp   "$OUT" dp \
    -DUSE_NEON=8 -DUSE_NEON_DOTPROD -DUSE_POPCNT -march=armv8.2-a+dotprod -target arm64-apple-macos13.0 \
    -- -target arm64-apple-macos13.0
build_dylib host_base "$OUT" base \
    -DUSE_NEON=8 -DUSE_POPCNT -target arm64-apple-macos13.0 \
    -- -target arm64-apple-macos13.0

# iOS slices for app packaging. Same flag sets as the host, with the iOS SDK.
# The dotprod build would SIGILL on pre-A13 devices, which is exactly why the
# Rust layer picks between them at runtime.
# SKIP_IOS_DEV=1 skips the device pair (simulator-only CI builds).
if command -v xcrun >/dev/null 2>&1; then
    SIM_SDK=$(xcrun --sdk iphonesimulator --show-sdk-path)
    DEV_SDK=$(xcrun --sdk iphoneos --show-sdk-path)
    if [ "${SKIP_IOS_DEV:-0}" != "1" ]; then
        build_dylib ios_dev_dp   "$OUT/ios_dev" dp \
            -DUSE_NEON=8 -DUSE_NEON_DOTPROD -DUSE_POPCNT -march=armv8.2-a+dotprod -target arm64-apple-ios16.0 -isysroot "$DEV_SDK" \
            -- -target arm64-apple-ios16.0 -isysroot "$DEV_SDK"
        build_dylib ios_dev_base "$OUT/ios_dev" base \
            -DUSE_NEON=8 -DUSE_POPCNT -target arm64-apple-ios16.0 -isysroot "$DEV_SDK" \
            -- -target arm64-apple-ios16.0 -isysroot "$DEV_SDK"
    fi
    build_dylib ios_sim_dp   "$OUT/ios_sim" dp \
        -DUSE_NEON=8 -DUSE_NEON_DOTPROD -DUSE_POPCNT -march=armv8.2-a+dotprod -target arm64-apple-ios16.0-simulator -isysroot "$SIM_SDK" \
        -- -target arm64-apple-ios16.0-simulator -isysroot "$SIM_SDK"
    build_dylib ios_sim_base "$OUT/ios_sim" base \
        -DUSE_NEON=8 -DUSE_POPCNT -target arm64-apple-ios16.0-simulator -isysroot "$SIM_SDK" \
        -- -target arm64-apple-ios16.0-simulator -isysroot "$SIM_SDK"
else
    echo "xcrun not found; skipping iOS dylib slices" >&2
fi

ls -la "$OUT"/libstockfish_*.dylib "$OUT"/ios_dev/*.dylib "$OUT"/ios_sim/*.dylib 2>/dev/null || true