#!/bin/sh
# Package the iOS artifacts for the Chess Analyzer app:
#   target/ios/ChessReviewerEngine.xcframework  — per-slice static Rust lib
#       plus the dotprod/base Stockfish dylib pair (Xcode embeds and signs
#       the dylibs; the Rust layer dlopens them via @rpath at runtime)
#   target/ios/swift/                            — UniFFI Swift bindings
#       (chess_reviewer_engine.swift, chess_analyzer_engineFFI.h,
#        chess_analyzer_engineFFI.modulemap)
#
# Requirements: Xcode (iOS SDKs), the Rust iOS targets
#   (rustup target add aarch64-apple-ios aarch64-apple-ios-sim), and a
#   Stockfish source checkout (SF_SRC; default ../../stockfish-19).
set -e
# Host RUSTFLAGS (e.g. -C target-cpu=native) must not leak into iOS
# cross-compilation; the fork's Makefile clears them the same way.
export RUSTFLAGS=
# CI builds ship to simulators only: SKIP_IOS_DEV=1 skips the device
# Stockfish dylib pair and the aarch64-apple-ios Rust build, producing a
# simulator-only xcframework a few minutes faster.
SKIP_IOS_DEV="${SKIP_IOS_DEV:-0}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

echo "==> Building Stockfish dylibs (host + iOS slices)…"
sh shim/build_dylibs.sh >/dev/null

echo "==> Cross-compiling the Rust library for iOS…"
if [ "$SKIP_IOS_DEV" = "1" ]; then
    cargo build --release --target aarch64-apple-ios-sim --lib
else
    cargo build --release --target aarch64-apple-ios --lib
    cargo build --release --target aarch64-apple-ios-sim --lib
fi

XCFW="$REPO/target/ios/ChessReviewerEngine.xcframework"
rm -rf "$XCFW"
mkdir -p "$XCFW/ios-arm64-simulator"

echo "==> Assembling $XCFW…"
if [ "$SKIP_IOS_DEV" != "1" ]; then
    mkdir -p "$XCFW/ios-arm64"
    cp target/aarch64-apple-ios/release/libchess_analyzer_engine.a \
       "$XCFW/ios-arm64/"
    cp shim/build/ios_dev/libstockfish_dp.dylib \
       shim/build/ios_dev/libstockfish_base.dylib \
       "$XCFW/ios-arm64/"
fi
cp target/aarch64-apple-ios-sim/release/libchess_analyzer_engine.a \
   "$XCFW/ios-arm64-simulator/"
cp shim/build/ios_sim/libstockfish_dp.dylib \
   shim/build/ios_sim/libstockfish_base.dylib \
   "$XCFW/ios-arm64-simulator/"

if [ "$SKIP_IOS_DEV" = "1" ]; then PLIST_DEVICE=""; else PLIST_DEVICE=1; fi

cat > "$XCFW/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AvailableLibraries</key>
	<array>
PLIST
# The device library entry is appended only for full (device+sim) builds.
if [ -n "$PLIST_DEVICE" ]; then
cat >> "$XCFW/Info.plist" <<'PLIST_DEVICE_ENTRY'
		<dict>
			<key>LibraryIdentifier</key>
			<string>ios-arm64</string>
			<key>LibraryPath</key>
			<string>libchess_analyzer_engine.a</string>
			<key>SupportedArchitectures</key>
			<array>
				<string>arm64</string>
			</array>
			<key>SupportedPlatform</key>
			<string>ios</string>
		</dict>
PLIST_DEVICE_ENTRY
fi

cat >> "$XCFW/Info.plist" <<'PLIST'
		<dict>
			<key>LibraryIdentifier</key>
			<string>ios-arm64-simulator</string>
			<key>LibraryPath</key>
			<string>libchess_analyzer_engine.a</string>
			<key>SupportedArchitectures</key>
			<array>
				<string>arm64</string>
			</array>
			<key>SupportedPlatform</key>
			<string>ios</string>
			<key>SupportedPlatformVariant</key>
			<string>simulator</string>
		</dict>
	</array>
	<key>CFBundlePackageType</key>
	<string>XFWK</string>
	<key>XCFormatVersion</key>
	<string>XCFW</string>
	<key>XCVersionMajor</key>
	<string>1</string>
	<key>XCFrameworkFormatVersion</key>
	<string>1.0</string>
</dict>
</plist>
PLIST

echo "==> Generating Swift bindings…"
cargo build --release --lib
mkdir -p target/ios/swift
cargo run --release --features bindgen-tool --bin chess-analyzer-uniffi-bindgen -- \
    generate \
    --library target/release/libchess_analyzer_engine.dylib \
    --language swift \
    --out-dir target/ios/swift

# The app stages the bindings under the rebranded name; the generator
# derives file names from the (unchanged) crate name, so rename the
# output. The FFI header/modulemap keep their crate-derived names —
# the app expects those as-is.
mv target/ios/swift/chess_analyzer_engine.swift \
   target/ios/swift/chess_reviewer_engine.swift

echo ""
echo "Done:"
ls -la "$XCFW/ios-arm64" 2>/dev/null || true
ls -la "$XCFW/ios-arm64-simulator"
ls -la target/ios/swift