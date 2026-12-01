#!/bin/sh
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_PATH="${1:-$ROOT_DIR/target/xcframework/PhoneCheck.xcframework}"

cd "$ROOT_DIR"
rustup target add aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin

cargo build --release --target aarch64-apple-ios
cargo build --release --target aarch64-apple-ios-sim
MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}" cargo build --release --target aarch64-apple-darwin

STAGE_HEADERS="$(mktemp -d "${TMPDIR:-/tmp}/phone-check-headers.XXXXXX")"
trap 'rm -rf "$STAGE_HEADERS"' EXIT

cp "$ROOT_DIR/include/phone_check.h" "$STAGE_HEADERS/phone_check.h"
cat > "$STAGE_HEADERS/module.modulemap" <<'EOF'
module PhoneCheck {
    header "phone_check.h"
    export *
}
EOF

rm -rf "$OUT_PATH"
mkdir -p "$(dirname "$OUT_PATH")"

DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}" \
xcodebuild -create-xcframework \
  -library "$ROOT_DIR/target/aarch64-apple-ios/release/libphone_check.a" \
  -headers "$STAGE_HEADERS" \
  -library "$ROOT_DIR/target/aarch64-apple-ios-sim/release/libphone_check.a" \
  -headers "$STAGE_HEADERS" \
  -library "$ROOT_DIR/target/aarch64-apple-darwin/release/libphone_check.a" \
  -headers "$STAGE_HEADERS" \
  -output "$OUT_PATH"

printf '%s\n' "Built XCFramework: $OUT_PATH"
