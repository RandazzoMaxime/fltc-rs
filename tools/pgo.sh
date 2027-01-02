#!/bin/bash
# Builds ftlr optimized with a profile of its own work (PGO): slower to build, faster to run.
#
#     tools/pgo.sh RECORDS        # a directory NAME.ftlr that FTLR_KEEP=1 left, of a program with the hash `-program`
#
# Needs the component `llvm-tools` of the toolchain. The result is in target/pgo.
set -euo pipefail
cd "$(dirname "$0")/.."
RECORDS=$1
WORK=$PWD/target/pgo-profile
HOST=x86_64-unknown-linux-gnu
PROFDATA=$(rustc --print sysroot)/lib/rustlib/$HOST/bin/llvm-profdata
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
LIBRARY=${FTLR_LIBRARY:-$HOME/.cache/ftlr/$VERSION/library}
mkdir -p "$WORK"
find "$WORK" -name '*.profraw' -delete

RUSTFLAGS="-Cprofile-generate=$WORK" cargo build --profile dist --target $HOST --target-dir target/pgo-gen --bin ftlr
FTL_STRICT=1 FTL_IMAGE=$WORK/image target/pgo-gen/$HOST/dist/ftlr "$LIBRARY" "$RECORDS" -program "$WORK/program.o" > /dev/null
"$PROFDATA" merge -o "$WORK/merged.profdata" "$WORK"/*.profraw

RUSTFLAGS="-Cprofile-use=$WORK/merged.profdata" cargo build --profile dist --target $HOST --target-dir target/pgo-use
mkdir -p target/pgo
cp target/pgo-use/$HOST/dist/{ftlr,cargo-ftlr} target/pgo/
ls -la target/pgo
