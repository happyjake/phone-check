#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
printf '%s\n' "Built target/aarch64-apple-ios/release/libphone_check.a"
printf '%s\n' "Public header: include/phone_check.h"
